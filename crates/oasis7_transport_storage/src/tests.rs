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
