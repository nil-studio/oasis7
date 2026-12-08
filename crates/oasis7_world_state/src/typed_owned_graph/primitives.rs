use super::*;
fn tree<K, V>(count: usize, retained: bool, fresh: bool) -> Result<usize> {
    let count = if retained && !fresh {
        count.max(1)
    } else {
        count
    };
    oasis7_proto::memory_budget::requested_btree_bytes::<K, V>(count).ok_or_else(overflow)
}
fn tree_walk<C: FnMut() -> bool>(n: usize, w: &mut Work<'_, '_, C>, d: usize) -> Result<()> {
    let height = (usize::BITS - n.max(1).leading_zeros()) as usize;
    w.scan(add(add(mul(n, 2)?, mul(height, 2)?)?, 1)?, 0, d)
}
macro_rules! scalar {
    ($($ty:ty),* $(,)?) => {
        $(
            impl Graph for $ty {
                fn children<const RETAINED: bool, C: FnMut() -> bool>(
                    &self,
                    work: &mut Work<'_, '_, C>,
                    depth: usize,
                ) -> Result<usize> {
                    work.visit(depth)?;
                    Ok(0)
                }
            }
        )*
    };
}
scalar!(
    (),
    bool,
    u8,
    u16,
    u32,
    u64,
    u128,
    usize,
    i8,
    i16,
    i32,
    i64,
    i128,
    isize,
    f32,
    f64,
    char
);
impl Graph for String {
    fn children<const R: bool, C: FnMut() -> bool>(
        &self,
        w: &mut Work<'_, '_, C>,
        d: usize,
    ) -> Result<usize> {
        w.scan(1, self.len(), d)?;
        Ok(if R { self.capacity() } else { self.len() })
    }
}
impl<T: Graph> Graph for Option<T> {
    fn children<const R: bool, C: FnMut() -> bool>(
        &self,
        w: &mut Work<'_, '_, C>,
        d: usize,
    ) -> Result<usize> {
        w.visit(d)?;
        match self {
            Some(v) => children::<R, _, _>(v, w, add(d, 1)?),
            None => Ok(0),
        }
    }
}
impl<T: Graph> Graph for Box<T> {
    fn children<const R: bool, C: FnMut() -> bool>(
        &self,
        w: &mut Work<'_, '_, C>,
        d: usize,
    ) -> Result<usize> {
        w.visit(d)?;
        add(
            size_of::<T>(),
            children::<R, _, _>(self.as_ref(), w, add(d, 1)?)?,
        )
    }
}
impl<T: Graph> Graph for Vec<T> {
    fn children<const R: bool, C: FnMut() -> bool>(
        &self,
        w: &mut Work<'_, '_, C>,
        d: usize,
    ) -> Result<usize> {
        w.scan(add(self.len(), 1)?, 0, d)?;
        let mut n = mul(if R { self.capacity() } else { self.len() }, size_of::<T>())?;
        for value in self {
            n = add(n, children::<R, _, _>(value, w, add(d, 1)?)?)?;
        }
        Ok(n)
    }
}
impl<T: Graph, const N: usize> Graph for [T; N] {
    fn children<const R: bool, C: FnMut() -> bool>(
        &self,
        w: &mut Work<'_, '_, C>,
        d: usize,
    ) -> Result<usize> {
        w.scan(add(N, 1)?, 0, d)?;
        let mut n = 0;
        for value in self {
            n = add(n, children::<R, _, _>(value, w, add(d, 1)?)?)?;
        }
        Ok(n)
    }
}
impl<K: Graph + Ord, V: Graph> Graph for BTreeMap<K, V> {
    fn children<const R: bool, C: FnMut() -> bool>(
        &self,
        w: &mut Work<'_, '_, C>,
        d: usize,
    ) -> Result<usize> {
        tree_walk(self.len(), w, d)?;
        let mut n = tree::<K, V>(self.len(), R, w.fresh_empty_trees)?;
        for (k, v) in self {
            n = add(n, children::<R, _, _>(k, w, add(d, 1)?)?)?;
            n = add(n, children::<R, _, _>(v, w, add(d, 1)?)?)?;
        }
        Ok(n)
    }
}
impl<K: Graph + Ord> Graph for BTreeSet<K> {
    fn children<const R: bool, C: FnMut() -> bool>(
        &self,
        w: &mut Work<'_, '_, C>,
        d: usize,
    ) -> Result<usize> {
        tree_walk(self.len(), w, d)?;
        let mut n = tree::<K, ()>(self.len(), R, w.fresh_empty_trees)?;
        for value in self {
            n = add(n, children::<R, _, _>(value, w, add(d, 1)?)?)?;
        }
        Ok(n)
    }
}
impl Graph for serde_json::Value {
    fn children<const R: bool, C: FnMut() -> bool>(
        &self,
        w: &mut Work<'_, '_, C>,
        d: usize,
    ) -> Result<usize> {
        use serde_json::Value;
        w.visit(d)?;
        match self {
            Value::Null | Value::Bool(_) | Value::Number(_) => Ok(0),
            Value::String(v) => children::<R, _, _>(v, w, add(d, 1)?),
            Value::Array(v) => children::<R, _, _>(v, w, add(d, 1)?),
            Value::Object(map) => {
                tree_walk(map.len(), w, add(d, 1)?)?;
                let mut n = tree::<String, Value>(map.len(), R, w.fresh_empty_trees)?;
                for (k, v) in map {
                    n = add(n, children::<R, _, _>(k, w, add(d, 2)?)?)?;
                    n = add(n, children::<R, _, _>(v, w, add(d, 2)?)?)?;
                }
                Ok(n)
            }
        }
    }
}

// Rust 1.96 VecDeque::clone allocates with_capacity(self.len()) before
// extending cloned elements; clone_from has a different reuse contract and
// is not used by this mode. Retained graphs keep the real backing capacity.
impl<T: Graph> Graph for std::collections::VecDeque<T> {
    fn children<const R: bool, C: FnMut() -> bool>(
        &self,
        w: &mut Work<'_, '_, C>,
        d: usize,
    ) -> Result<usize> {
        w.scan(add(self.len(), 1)?, 0, d)?;
        let mut n = mul(if R { self.capacity() } else { self.len() }, size_of::<T>())?;
        for value in self {
            n = add(n, children::<R, _, _>(value, w, add(d, 1)?)?)?;
        }
        Ok(n)
    }
}
