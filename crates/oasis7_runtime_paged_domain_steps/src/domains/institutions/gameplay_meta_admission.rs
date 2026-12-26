//! Native personal progression admission over an existing current Actor view.
use crate::Action;

pub struct Grant<'a> {
    pub operator: &'a str,
    pub target: &'a str,
    pub track: &'a str,
    pub points: i64,
    pub achievement: Option<&'a str>,
}

impl<'a> Grant<'a> {
    pub fn from_action(action: &'a Action) -> Option<Self> {
        let Action::GrantMetaProgress {
            operator_agent_id,
            target_agent_id,
            track,
            points,
            achievement_id,
        } = action
        else {
            return None;
        };
        Some(Self {
            operator: operator_agent_id,
            target: target_agent_id,
            track,
            points: *points,
            achievement: achievement_id.as_deref(),
        })
    }
}

pub enum Denial<'a> {
    Missing(&'a str),
    InvalidAmount(i64),
    Rule(&'static str),
}

pub trait Read {
    type Error;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn read_text(&mut self, text: &str) -> Result<(), Self::Error>;
}

pub fn admit<'a, R: Read>(
    mut grant: Grant<'a>,
    read: &mut R,
) -> Result<Result<Grant<'a>, Denial<'a>>, R::Error> {
    for id in [grant.operator, grant.target] {
        if !read.actor_exists(id)? {
            return Ok(Err(Denial::Missing(id)));
        }
    }
    read.read_text(grant.track)?;
    grant.track = grant.track.trim();
    if grant.track.is_empty() {
        return Ok(Err(Denial::Rule("meta progression track cannot be empty")));
    }
    if grant.points == 0 {
        return Ok(Err(Denial::InvalidAmount(grant.points)));
    }
    if let Some(achievement) = grant.achievement {
        read.read_text(achievement)?;
        let achievement = achievement.trim();
        if achievement.is_empty() {
            return Ok(Err(Denial::Rule("achievement_id cannot be empty")));
        }
        grant.achievement = Some(achievement);
    }
    Ok(Ok(grant))
}
