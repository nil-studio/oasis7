//! The original closed Native header vocabulary, without a HashMap allocation.
//! Values borrow the actual input. This is storage, not source qualification.
const NAMES: [&str; 11] = [
    "host",
    "content-length",
    "transfer-encoding",
    "content-encoding",
    "origin",
    "x-oasis7-signed-request",
    "x-oasis7-session-certificate",
    "x-oasis7-upload-token",
    "access-control-request-method",
    "access-control-request-headers",
    "content-type",
];

pub(crate) struct HeadFields<'a> {
    values: [Option<&'a str>; NAMES.len()],
}
impl<'a> HeadFields<'a> {
    pub(crate) fn new() -> Self {
        Self {
            values: [None; NAMES.len()],
        }
    }
    pub(crate) fn insert_native(
        &mut self,
        name: &str,
        value: &'a str,
        data: bool,
    ) -> Option<&'a str> {
        let index = NAMES
            .iter()
            .position(|known| name.eq_ignore_ascii_case(known))?;
        if !data && NAMES[index] == "content-type" {
            return None;
        }
        self.values[index].replace(value)
    }
    pub(crate) fn get(&self, name: &str) -> Option<&&'a str> {
        let index = NAMES.iter().position(|known| *known == name)?;
        self.values[index].as_ref()
    }
    pub(crate) fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
}

#[cfg(test)]
#[path = "orthogonal_blob_head_fields_tests.rs"]
mod tests;
