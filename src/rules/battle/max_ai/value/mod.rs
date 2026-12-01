//! The value network's laboratory (Razdor's; the 2026-12-01 brief): a small net trained by
//! self-play to stand in for most of «Максимум»'s rollout leaf evaluation
//! (`docs/flows/value-net.md`). Lab only: the search reads the net only through
//! `MaxBudget::value_net`, which the game never sets, and the dataset's pipeline (`gen`) and
//! the tests are compiled for the tests alone.
//!
//! - [`features`]: a battle position as a fixed vector of integers, the net's input. The
//!   same code will encode the leaves in the search, so it is complete (every field
//!   [`Battle::max_key`] names is in it, or is listed there as never read by the rules once
//!   the battle began), relative to the side to move, and made of unit stats and bonuses,
//!   never unit ids (mods and community maps change the units).
//! - [`gen`]: the self-play and position pipeline: battle starts of the installs, games
//!   played by the original's AI and by «Максимум», and every position labelled by a rollout
//!   (today's leaf evaluation) and by a «Максимум» against «Максимум» game from there.
//!
//! Integer arithmetic only, so that the same position gives the same vector on x86 and ARM
//! (the bench and the quick battle promise the same numbers on every machine).

pub(crate) mod features;
pub(crate) mod net;
#[cfg(test)]
pub(crate) mod gen;
#[cfg(test)]
mod tests;
