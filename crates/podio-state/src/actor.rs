use std::fmt;

use crate::Error;

/// Who acts on a store: `central`, or `<tier>/<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    Central,
    Domain(String),
    Task(String),
    /// The person on the page, by login.
    User(String),
    /// One of the engine's own processes, e.g. `kit/page`.
    Kit(String),
}

impl Actor {
    pub fn parse(s: &str) -> Result<Actor, Error> {
        if s == "central" {
            return Ok(Actor::Central);
        }
        let bad = || Error::Actor(s.to_string());
        let (tier, name) = s.split_once('/').ok_or_else(bad)?;
        if name.is_empty() {
            return Err(bad());
        }
        let name = name.to_string();
        match tier {
            "domain" => Ok(Actor::Domain(name)),
            "task" => Ok(Actor::Task(name)),
            "user" => Ok(Actor::User(name)),
            "kit" => Ok(Actor::Kit(name)),
            _ => Err(bad()),
        }
    }

    /// `PODIO_ACTOR`, else central.
    pub fn from_env() -> Result<Actor, Error> {
        match std::env::var("PODIO_ACTOR") {
            Ok(s) if !s.is_empty() => Actor::parse(&s),
            _ => Ok(Actor::Central),
        }
    }
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Actor::Central => f.write_str("central"),
            Actor::Domain(n) => write!(f, "domain/{n}"),
            Actor::Task(n) => write!(f, "task/{n}"),
            Actor::User(n) => write!(f, "user/{n}"),
            Actor::Kit(n) => write!(f, "kit/{n}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints() {
        for s in [
            "central",
            "domain/app",
            "task/app",
            "user/a@b.c",
            "kit/page",
        ] {
            assert_eq!(Actor::parse(s).unwrap().to_string(), s);
        }
        for s in ["", "domain/", "steward/x", "app"] {
            assert!(Actor::parse(s).is_err(), "{s}");
        }
    }
}
