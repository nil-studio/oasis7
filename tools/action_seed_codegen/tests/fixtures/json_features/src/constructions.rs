use std::collections::BTreeMap;

pub(crate) trait Fixture: Sized {
    fn fixture() -> Self;
    fn each(mut f: impl FnMut(Self)) {
        f(Self::fixture());
    }
}
macro_rules! primitive_fixture {
    ($($t:ty=>$v:expr),*) => {$(impl Fixture for $t { fn fixture()->Self {$v} })*};
}
primitive_fixture!(u8=>1,u16=>1,u32=>1,u64=>1,u128=>1,usize=>1,i8=>1,i16=>1,i32=>1,i64=>1,bool=>true,f32=>1.25,f64=>1.25);
impl Fixture for String {
    fn fixture() -> Self {
        "fixture".into()
    }
}
impl<T> Fixture for Option<T> {
    fn fixture() -> Self {
        None
    }
}
impl<T> Fixture for Vec<T> {
    fn fixture() -> Self {
        Vec::new()
    }
}
impl<K, V> Fixture for BTreeMap<K, V> {
    fn fixture() -> Self {
        Self::new()
    }
}
impl<T> Fixture for std::collections::BTreeSet<T> {
    fn fixture() -> Self {
        Self::new()
    }
}
impl<T: Fixture> Fixture for Box<T> {
    fn fixture() -> Self {
        Box::new(T::fixture())
    }
}
impl<T: Fixture, const N: usize> Fixture for [T; N] {
    fn fixture() -> Self {
        std::array::from_fn(|_| T::fixture())
    }
}
impl Fixture for serde_json::Value {
    fn fixture() -> Self {
        Self::Null
    }
}
impl Fixture for oasis7_agent_api::world_action::MaterialLedgerId {
    fn fixture() -> Self {
        Self::World
    }
}
#[path = "constructions/generated.rs"]
mod generated;
