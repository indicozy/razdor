//! The value network's laboratory (Razdor's; the 2026-12-01 brief): a small net meant to stand in
//! for most of «Максимум»'s rollout leaf evaluation (`docs/flows/value-net.md`). The search does
//! not read the net yet: `MaxBudget::value_net` is not wired, so the game never sets it.
//!
//! - [`features`]: a battle position as a fixed vector of integers, the net's input. It is
//!   complete (every field [`Battle::max_key`] names is in it, or is listed there as never read by
//!   the rules once the battle began), relative to the side to move, and made of unit stats and
//!   bonuses, never unit ids (mods and community maps change the units).
//! - [`net`]: the net's weights and their integer evaluation.
//!
//! Integer arithmetic only, so that the same position gives the same vector on x86 and ARM
//! (the bench and the quick battle promise the same numbers on every machine).

pub(crate) mod features;
// `net` is left out until the search reads the net (`MaxBudget::value_net`): its evaluation has no caller.

// The battle net f32 evaluation of the exported .bnet (lab code: no caller in the game yet).
pub(crate) mod bnet;
