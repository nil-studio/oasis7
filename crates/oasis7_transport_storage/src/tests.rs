use super::*;
use std::{cell::Cell, convert::Infallible, rc::Rc};
fn work(_: u64, _: u64) -> Result<(), Infallible> {
    Ok(())
}

#[test]
fn growth_requires_old_and_new_backing_at_once_and_preserves_values_on_failure() {
    let pool = MemoryBudget::new(23, 0).unwrap();
    let mut values = Buffer::new(&pool);
    values.try_push(11u64, work).unwrap();
    assert_eq!(pool.used(), 8);
    assert_eq!(
        values.try_push(12u64, work),
        Err((
            Error::Memory {
                cause: MemoryLimitExceeded {
                    requested: 16,
                    used: 8,
                    admission_limit: 23
                },
                class: MemoryClass::Ordinary
            },
            12
        ))
    );
    assert_eq!(values.as_slice(), &[11]);
    assert_eq!(pool.used(), 8);
    drop(values);
    assert_eq!(pool.used(), 0);
    let pool = MemoryBudget::new(24, 0).unwrap();
    let mut values = Buffer::new(&pool);
    values.try_push(11u64, work).unwrap();
    values.try_push(12u64, work).unwrap();
    assert_eq!(values.as_slice(), &[11, 12]);
    assert_eq!(pool.used(), 16);
    drop(values);
    assert_eq!(pool.used(), 0);
}

#[test]
fn spare_capacity_still_requires_write_work_before_mutation() {
    let pool = MemoryBudget::new(64, 0).unwrap();
    let mut values = Buffer::new(&pool);
    values.try_reserve_exact(8, work).unwrap();
    assert_eq!(
        values.try_push(7u64, |_, _| Err("cancelled")),
        Err((Error::Work("cancelled"), 7))
    );
    assert!(values.is_empty());
    assert_eq!(pool.used(), 64);
    drop(values);
    assert_eq!(pool.used(), 0);
}

#[test]
fn zeroed_receive_tail_needs_work_and_overlap_credit_before_becoming_visible() {
    let pool = MemoryBudget::new(11, 0).unwrap();
    let mut bytes = Buffer::new(&pool);
    bytes.try_extend_from_slice(b"abcd", work).unwrap();
    let original = bytes.as_slice().as_ptr();
    assert_eq!(
        bytes.try_extend_zeroed(3, |_, _| Err("cancelled")),
        Err(Error::Work("cancelled"))
    );
    assert!(matches!(
        bytes.try_extend_zeroed(4, work),
        Err(Error::Memory { .. })
    ));
    assert_eq!(bytes.as_slice(), b"abcd");
    assert_eq!(bytes.as_slice().as_ptr(), original);
    assert_eq!(pool.used(), 4);

    bytes.try_extend_zeroed(3, work).unwrap();
    assert_eq!(bytes.as_slice(), b"abcd\0\0\0");
    assert_eq!(bytes.capacity(), 7);
    assert_eq!(pool.used(), 7);
    drop(bytes);
    assert_eq!(pool.used(), 0);
}

#[derive(Debug)]
struct Child {
    pool: MemoryBudget,
    observed: Rc<Cell<usize>>,
    panic: bool,
}
impl Drop for Child {
    fn drop(&mut self) {
        self.observed.set(self.pool.used());
        assert!(self.pool.used() >= size_of::<Child>());
        assert!(!self.panic, "intentional element destructor panic");
    }
}
#[test]
fn element_dies_before_backing_fee_even_when_element_destructor_panics() {
    for panic in [false, true] {
        let pool = MemoryBudget::new(4096, 0).unwrap();
        let observed = Rc::new(Cell::new(0));
        let mut values = Buffer::new(&pool);
        values
            .try_push(
                Child {
                    pool: pool.clone(),
                    observed: observed.clone(),
                    panic,
                },
                work,
            )
            .unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(values)));
        assert_eq!(result.is_err(), panic);
        assert_eq!(observed.get(), size_of::<Child>());
        assert_eq!(pool.used(), 0);
    }
}

#[test]
fn backing_source_transfer_requires_the_complete_destination_credit_before_refund() {
    let pool = MemoryBudget::new(15, 0).unwrap();
    let mut buffer = Buffer::new(&pool);
    buffer.try_extend_from_slice(b"12345678", work).unwrap();
    let original = buffer.as_slice().as_ptr();
    let (error, destination) = buffer
        .try_move_backing_to(Account::from_parent(&pool), work)
        .err()
        .unwrap();
    assert_eq!(
        error,
        Error::Memory {
            cause: MemoryLimitExceeded {
                requested: 8,
                used: 8,
                admission_limit: 15
            },
            class: MemoryClass::Ordinary,
        }
    );
    assert!(destination.uses_parent(&pool));
    assert_eq!(buffer.as_slice(), b"12345678");
    assert_eq!(buffer.as_slice().as_ptr(), original);
    assert_eq!(pool.used(), 8);
    drop(buffer);
    assert_eq!(pool.used(), 0);

    let pool = MemoryBudget::new(16, 0).unwrap();
    let mut buffer = Buffer::new(&pool);
    buffer.try_extend_from_slice(b"12345678", work).unwrap();
    let original = buffer.as_slice().as_ptr();
    let mut observed_peak = 0;
    buffer
        .try_move_backing_to(Account::from_parent(&pool), |_, _| {
            observed_peak = observed_peak.max(pool.used());
            Ok::<(), Infallible>(())
        })
        .unwrap_or_else(|_| panic!("complete destination funding"));
    assert_eq!(buffer.as_slice().as_ptr(), original);
    assert_eq!(buffer.as_slice(), b"12345678");
    assert_eq!(pool.used(), 8);
    // No callbacks occur after acquiring the destination lease. Budget N is
    // independently proved by the 15-byte failure and 16-byte success above.
    assert_eq!(observed_peak, 8);
    drop(buffer);
    assert_eq!(pool.used(), 0);
}

#[test]
fn cancelled_and_foreign_backing_transfer_cannot_refund_or_change_the_source() {
    let pool = MemoryBudget::new(16, 0).unwrap();
    let foreign = MemoryBudget::new(16, 0).unwrap();
    let mut buffer = Buffer::new(&pool);
    buffer.try_extend_from_slice(b"abcdefgh", work).unwrap();
    let (error, destination) = buffer
        .try_move_backing_to(Account::from_parent(&foreign), work)
        .err()
        .unwrap();
    assert_eq!(error, Error::ForeignPool);
    assert!(destination.uses_parent(&foreign));
    let (error, _) = buffer
        .try_move_backing_to(Account::from_parent(&pool), |_, _| Err("cancelled"))
        .err()
        .unwrap();
    assert_eq!(error, Error::Work("cancelled"));
    assert!(buffer.backing_uses_budget(&pool));
    assert_eq!(buffer.as_slice(), b"abcdefgh");
    assert_eq!(pool.used(), 8);
    assert_eq!(foreign.used(), 0);
    drop(buffer);
    assert_eq!(pool.used(), 0);
}
