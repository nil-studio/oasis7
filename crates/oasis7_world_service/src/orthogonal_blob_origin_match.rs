//! Matches a Native Origin value while retaining only configuration references.

pub(super) const MAX_ORIGINS: usize = u8::BITS as usize;

pub(super) struct OriginMatch<'a> {
    origins: &'a [String],
    candidates: u8,
    matched: usize,
}

impl<'a> OriginMatch<'a> {
    pub(super) fn new(origins: &'a [String]) -> Self {
        assert!(origins.len() <= MAX_ORIGINS);
        Self {
            origins,
            candidates: ((1_u16 << origins.len()) - 1) as u8,
            matched: 0,
        }
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) {
        if self.candidates == 0 {
            return;
        }
        // The complete Native head is bounded before the matcher sees it.
        let end = self.matched + bytes.len();
        for (index, origin) in self.origins.iter().enumerate() {
            let bit = 1 << index;
            if self.candidates & bit != 0 && origin.as_bytes().get(self.matched..end) != Some(bytes)
            {
                self.candidates &= !bit;
            }
        }
        self.matched = end;
    }

    pub(super) fn finish(self) -> Option<&'a str> {
        self.origins
            .iter()
            .enumerate()
            .find(|(index, origin)| {
                self.candidates & (1 << index) != 0 && origin.len() == self.matched
            })
            .map(|(_, origin)| origin.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_matches_require_the_complete_exact_origin() {
        let origins = [
            "https://a.example",
            "https://a.example:443",
            "https://b.example",
            "https://c.example",
            "https://d.example",
            "https://e.example",
            "https://f.example",
            "https://g.example",
        ]
        .map(String::from);
        for value in [
            "",
            "https://a.examp",
            "https://a.example",
            "https://a.example:443",
            "https://g.example",
            "https://g.example ",
            "https://G.example",
        ] {
            let bytes = value.as_bytes();
            let expected = origins.iter().find(|origin| *origin == value);
            for split in 0..=bytes.len() {
                let mut candidate = OriginMatch::new(&origins);
                candidate.feed(&bytes[..split]);
                candidate.feed(&bytes[split..]);
                assert_eq!(candidate.finish(), expected.map(String::as_str));
            }
        }
        let mut empty = OriginMatch::new(&[]);
        empty.feed(b"https://a.example");
        assert_eq!(empty.finish(), None);
    }
}
