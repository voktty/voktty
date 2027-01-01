use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Budget {
    pub credits: u64,
    pub turns: u32,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Bounds<'a> {
    pub credits: Option<u64>,
    pub turns: Option<u32>,
    pub duration: Option<Duration>,
    pub tools: Option<&'a [&'a str]>,
}

impl Budget {
    pub(super) fn reserve(
        self,
        bounds: Bounds<'_>,
        remaining: Duration,
        allowed: &[&str],
    ) -> Option<(Self, Self)> {
        let duration = bounds.duration?;
        let reserved = Self {
            credits: bounds.credits?,
            turns: bounds.turns?,
        };
        if reserved.turns == 0
            || duration.is_zero()
            || duration > remaining
            || bounds.tools?.iter().any(|tool| !allowed.contains(tool))
        {
            return None;
        }
        let balance = Self {
            credits: self.credits.checked_sub(reserved.credits)?,
            turns: self.turns.checked_sub(reserved.turns)?,
        };
        Some((balance, reserved))
    }

    pub(super) fn turn(self, credits: u64, tool: &str, bounds: Bounds<'_>) -> Option<Self> {
        if !bounds.tools?.contains(&tool) {
            return None;
        }
        Some(Self {
            credits: self.credits.checked_sub(credits)?,
            turns: self.turns.checked_sub(1)?,
        })
    }
}
