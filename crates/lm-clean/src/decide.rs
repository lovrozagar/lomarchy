//! Which group an item lands in, and why. Pure: facts in, answer out.

use std::time::{Duration, SystemTime};

use lm_core::config::{ComesBack, Decide};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Group {
    Goes,
    YourCall,
    Stays,
}

impl Group {
    pub const ALL: [Self; 3] = [Self::Goes, Self::YourCall, Self::Stays];

    pub fn title(self) -> &'static str {
        match self {
            Self::Goes => "Goes",
            Self::YourCall => "Your call",
            Self::Stays => "Stays",
        }
    }
}

/// The answer of a check that can also fail.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Check {
    #[default]
    No,
    Yes(String),
    Unclear(String),
}

/// What makes an item old enough.
#[derive(Clone, Debug, PartialEq)]
pub enum Age {
    /// Untouched for this many days.
    Days(u32),
    /// Its own tool says nothing uses it. The text says so.
    Unused(String),
    /// Over a limit from the config.
    Over(String),
    /// Under such a limit.
    Within(String),
    /// Chosen by hand, so age does not matter.
    Any,
}

/// What is asked of an item, from its task and the config.
#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    pub age: Age,
    pub decide: Decide,
    pub deep: bool,
    pub cost: ComesBack,
    /// Why it is only asked about: no task covers it.
    pub no_task: Option<String>,
}

/// What was found out about an item.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    /// Protected, or named in `clean.keep` or `clean.scratchKeep`.
    pub kept: Option<String>,
    pub in_use: Check,
    /// Uncommitted or unpushed work in a git checkout.
    pub work: Check,
    pub last_use: Result<SystemTime, String>,
    /// Any other check that failed.
    pub unclear: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    Kept(String),
    InUse(String),
    Work(String),
    Recent(u64),
    Within(String),
    Unclear(String),
    TaskAsks,
    Deep,
    GoneForGood,
    NoTask(String),
    Told,
    Over(String),
    Unused(String),
    Stale(u64, ComesBack),
}

impl Why {
    pub fn group(&self) -> Group {
        match self {
            Self::Kept(_) | Self::InUse(_) | Self::Work(_) | Self::Recent(_) | Self::Within(_) => {
                Group::Stays
            }
            Self::Unclear(_) | Self::TaskAsks | Self::Deep | Self::GoneForGood | Self::NoTask(_) => {
                Group::YourCall
            }
            Self::Told | Self::Over(_) | Self::Unused(_) | Self::Stale(..) => Group::Goes,
        }
    }

    pub fn text(&self) -> String {
        match self {
            Self::Kept(text) | Self::InUse(text) | Self::Work(text) | Self::Within(text) => text.clone(),
            Self::Over(text) | Self::Unused(text) | Self::NoTask(text) => text.clone(),
            Self::Recent(0) => "Used in the last day".into(),
            Self::Recent(days) => format!("Used {} ago", count(*days, "day")),
            Self::Unclear(text) => format!("Not certain: {text}"),
            Self::TaskAsks => "You set this task to always ask".into(),
            Self::Deep => "Part of a deep clean, which costs more to undo".into(),
            Self::GoneForGood => "These do not come back by themselves".into(),
            Self::Told => "You set this task to go without a question".into(),
            Self::Stale(days, ComesBack::Itself) => {
                format!("Untouched for {}, refills by itself", count(*days, "day"))
            }
            Self::Stale(days, _) => format!("Untouched for {}, can be made again", count(*days, "day")),
        }
    }

    /// Whether two items are alike enough to share a step or a line.
    pub fn like(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Unclear(a), Self::Unclear(b)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

pub fn count(number: u64, thing: &str) -> String {
    format!("{number} {thing}{}", if number == 1 { "" } else { "s" })
}

pub fn days_since(time: SystemTime, now: SystemTime) -> u64 {
    now.duration_since(time).unwrap_or(Duration::ZERO).as_secs() / 86_400
}

/// Stays is settled first, so nothing below can take an item out of it. Then a
/// failed check always asks. Only an item that passed both can go.
pub fn decide(facts: &Facts, policy: &Policy, now: SystemTime) -> Why {
    if let Some(kept) = &facts.kept {
        return Why::Kept(kept.clone());
    }
    if let Check::Yes(by) = &facts.in_use {
        return Why::InUse(by.clone());
    }
    if let Check::Yes(work) = &facts.work {
        return Why::Work(work.clone());
    }
    if let Age::Within(limit) = &policy.age {
        return Why::Within(limit.clone());
    }
    let mut untouched = 0;
    let mut unclear = None;
    if let Age::Days(limit) = policy.age {
        match &facts.last_use {
            Ok(time) => {
                untouched = days_since(*time, now);
                if untouched < u64::from(limit) {
                    return Why::Recent(untouched);
                }
            }
            Err(error) => unclear = Some(error.clone()),
        }
    }
    for check in [&facts.in_use, &facts.work] {
        if let Check::Unclear(error) = check {
            unclear.get_or_insert_with(|| error.clone());
        }
    }
    if let Some(error) = unclear.or_else(|| facts.unclear.clone()) {
        return Why::Unclear(error);
    }
    if let Some(reason) = &policy.no_task {
        return Why::NoTask(reason.clone());
    }
    match policy.decide {
        Decide::Ask => return Why::TaskAsks,
        Decide::Go => return Why::Told,
        Decide::Auto => {}
    }
    if policy.deep {
        return Why::Deep;
    }
    match (&policy.age, policy.cost) {
        (Age::Over(limit), _) => Why::Over(limit.clone()),
        (_, ComesBack::Never) => Why::GoneForGood,
        (Age::Unused(text), _) => Why::Unused(text.clone()),
        _ => Why::Stale(untouched, policy.cost),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(20_000 * DAY)
    }

    fn used(days: u64) -> Result<SystemTime, String> {
        Ok(now() - Duration::from_secs(days * DAY))
    }

    fn facts() -> Facts {
        Facts { kept: None, in_use: Check::No, work: Check::No, last_use: used(30), unclear: None }
    }

    fn policy() -> Policy {
        Policy {
            age: Age::Days(14),
            decide: Decide::Auto,
            deep: false,
            cost: ComesBack::Itself,
            no_task: None,
        }
    }

    fn yes() -> Check {
        Check::Yes("yes".into())
    }

    fn unclear() -> Check {
        Check::Unclear("failed".into())
    }

    fn over() -> Age {
        Age::Over("over journalMax".into())
    }

    /// One line per phrase of the table in SPEC section 3 and per numbered rule.
    #[test]
    fn follows_the_specification() {
        use Group::*;
        let unused = Age::Unused("unused".into());
        let within = Age::Within("within".into());
        let cases: Vec<(&str, Facts, Policy, Group)> = vec![
            // Goes
            ("stale cache that refills", facts(), policy(), Goes),
            ("stale build output", facts(), Policy { cost: ComesBack::Rebuild, ..policy() }, Goes),
            ("over a limit you set", facts(), Policy { age: over(), ..policy() }, Goes),
            (
                "over a limit, even when it never comes back",
                facts(),
                Policy { age: over(), cost: ComesBack::Never, ..policy() },
                Goes,
            ),
            ("unused according to its tool", facts(), Policy { age: unused, ..policy() }, Goes),
            // Your call
            ("never comes back", facts(), Policy { cost: ComesBack::Never, ..policy() }, YourCall),
            ("deep task", facts(), Policy { deep: true, ..policy() }, YourCall),
            ("no task covers it", facts(), Policy { no_task: Some("big".into()), ..policy() }, YourCall),
            ("last use unknown", Facts { last_use: Err("no".into()), ..facts() }, policy(), YourCall),
            // Stays
            ("in use", Facts { in_use: yes(), ..facts() }, policy(), Stays),
            ("kept", Facts { kept: Some("keep".into()), ..facts() }, policy(), Stays),
            ("not stale", Facts { last_use: used(13), ..facts() }, policy(), Stays),
            ("exactly stale", Facts { last_use: used(14), ..facts() }, policy(), Goes),
            ("unsaved git work", Facts { work: yes(), ..facts() }, policy(), Stays),
            ("within a limit", facts(), Policy { age: within, ..policy() }, Stays),
            // Rule 1: a failed check asks, and never frees something that stays.
            ("use unclear", Facts { in_use: unclear(), ..facts() }, policy(), YourCall),
            ("git unclear", Facts { work: unclear(), ..facts() }, policy(), YourCall),
            ("other check", Facts { unclear: Some("x".into()), ..facts() }, policy(), YourCall),
            (
                "a failed check beats a limit",
                Facts { in_use: unclear(), ..facts() },
                Policy { age: over(), ..policy() },
                YourCall,
            ),
            (
                "a failed check on something recent",
                Facts { work: unclear(), last_use: used(1), ..facts() },
                policy(),
                Stays,
            ),
            // Rule 2: `decide` moves only between Goes and Your call.
            ("ask", facts(), Policy { decide: Decide::Ask, ..policy() }, YourCall),
            (
                "ask on a limit",
                facts(),
                Policy { decide: Decide::Ask, age: over(), ..policy() },
                YourCall,
            ),
            (
                "go on never",
                facts(),
                Policy { decide: Decide::Go, cost: ComesBack::Never, ..policy() },
                Goes,
            ),
            ("go on deep", facts(), Policy { decide: Decide::Go, deep: true, ..policy() }, Goes),
            (
                "go does not settle a failed check",
                Facts { work: unclear(), ..facts() },
                Policy { decide: Decide::Go, ..policy() },
                YourCall,
            ),
            (
                "a date in the near future is not old",
                Facts { last_use: Ok(now() + Duration::from_secs(DAY)), ..facts() },
                policy(),
                Stays,
            ),
        ];
        for (name, facts, policy, group) in cases {
            let why = decide(&facts, &policy, now());
            assert_eq!(why.group(), group, "{name}: {why:?}");
            assert!(!why.text().is_empty(), "{name}");
        }
    }

    #[test]
    fn nothing_moves_an_item_out_of_stays() {
        let stays = [
            Facts { in_use: yes(), ..facts() },
            Facts { kept: Some("keep".into()), ..facts() },
            Facts { work: yes(), ..facts() },
            Facts { last_use: used(2), ..facts() },
        ];
        for facts in stays {
            for word in Decide::ALL {
                for deep in [false, true] {
                    for cost in ComesBack::ALL {
                        let policy = Policy { decide: *word, deep, cost: *cost, ..policy() };
                        assert_eq!(decide(&facts, &policy, now()).group(), Group::Stays);
                    }
                }
            }
        }
    }
}
