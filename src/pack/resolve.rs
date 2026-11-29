//! The trait the package compiler resolves its story references through: where a base-game id or a
//! map's own army or building is. A package that names none of them is resolved with [`NoScenario`].

use crate::rules::content::{ItemId, UnitId};
use crate::rules::events::ArmyId;

/// Where a package's ids of the base game and of the scenario are. `dt:` aliases come from the
/// alias table; these are what a package's own units and items resolve to (the compile step of
/// the package's units), and the scenario's armies and buildings.
pub trait Resolve {
    /// A unit of this package (`units/*.toml`).
    fn unit(&self, local: &str) -> Option<UnitId>;
    /// An item of this package (`items/*.toml`).
    fn item(&self, local: &str) -> Option<ItemId>;
    /// A scenario army by its name.
    fn army(&self, name: &str) -> Option<ArmyId>;
    /// A scenario building by its name (its scenario id).
    fn building(&self, name: &str) -> Option<u16>;
}

/// A resolver for a package that names no units or items of its own and no scenario.
pub struct NoScenario;

impl Resolve for NoScenario {
    fn unit(&self, _: &str) -> Option<UnitId> {
        None
    }
    fn item(&self, _: &str) -> Option<ItemId> {
        None
    }
    fn army(&self, _: &str) -> Option<ArmyId> {
        None
    }
    fn building(&self, _: &str) -> Option<u16> {
        None
    }
}
