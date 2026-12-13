//! One H1 request per carrier. Plain TCP can release its admission after the
//! request. TLS still owns record state in that slot until close_notify.
use super::*;

pub(crate) enum H1Slot<'a> {
    Plain(Admission<'a>),
    #[cfg(target_os = "linux")]
    Native(&'a Admission<'a>),
}

impl H1Slot<'_> {
    pub(crate) fn slot(&self) -> &Admission<'_> {
        match self {
            Self::Plain(slot) => slot,
            #[cfg(target_os = "linux")]
            Self::Native(slot) => slot,
        }
    }
}

pub(crate) trait H1Carrier: Read + Write {
    fn head<'a, 'origin>(
        &mut self,
        slot: &'a Admission<'_>,
        origins: &'origin [String],
        cors: &mut CorsHeaders<'origin>,
    ) -> Result<(Head, AuthorityPayloads<'a>)>
    where
        Self: 'a;
    fn check_end(&mut self) -> Result<()>;
    fn deadline_mut(&mut self) -> &mut Instant;
    fn remaining(&self) -> io::Result<Duration>;
}

impl H1Carrier for Timed<'_> {
    fn head<'a, 'origin>(
        &mut self,
        slot: &'a Admission<'_>,
        origins: &'origin [String],
        cors: &mut CorsHeaders<'origin>,
    ) -> Result<(Head, AuthorityPayloads<'a>)>
    where
        Self: 'a,
    {
        read_head(self, origins, slot, true)?.parse(cors)
    }
    fn check_end(&mut self) -> Result<()> {
        no_extra(self)
    }
    fn deadline_mut(&mut self) -> &mut Instant {
        &mut self.deadline
    }
    fn remaining(&self) -> io::Result<Duration> {
        Timed::remaining(self)
    }
}
