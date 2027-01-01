//! Which of the recommended rune pages to suggest to a player who doesn't know
//! which one to take.
//!
//! The rule is a simple one, and all of it is in [`suggest`], so that a better
//! one can take its place: one that looks at what you play, for example.

use std::cmp::Reverse;

use oxward_ui::model::{Position, RecommendedPage, Suggested};

/// The id of the page to suggest, and why. `mine` is your role, or
/// [`Position::None`] when there are no roles.
///
/// That is a page with the keystone that most of the pages for your role have,
/// and of those the one that shares the most runes with the others. `None` when
/// no keystone has a majority: to a beginner, no suggestion is better than a
/// guess. The order of the pages doesn't matter, because League's own says
/// nothing about how good or how common they are.
pub fn suggest<'a>(
    pages: impl Iterator<Item = &'a RecommendedPage>,
    mine: &Position,
) -> Option<(u64, Suggested)> {
    // Without roles, League gives the pages for the champion's main one.
    let counts = |page: &&RecommendedPage| *mine == Position::None || page.role.is_none();
    let pages: Vec<_> = pages.filter(counts).collect();
    let same_keystone = |page: &RecommendedPage| {
        let keystone = page.names.keystone();
        let same = pages.iter().filter(|p| p.names.keystone() == keystone);
        same.count()
    };
    let in_common = |page: &RecommendedPage| -> usize {
        let others = pages.iter().filter(|other| other.id != page.id);
        let shared = |other: &&RecommendedPage| {
            let on_other = |rune: &&str| other.names.runes().any(|r| r == *rune);
            page.names.runes().filter(on_other).count()
        };
        others.map(shared).sum()
    };
    let best = pages
        .iter()
        .filter(|page| same_keystone(page) > 1 && same_keystone(page) * 2 > pages.len())
        // Between equal pages the names decide, so that it is always the same one.
        .max_by_key(|page| {
            let names: Vec<_> = page.names.runes().collect();
            (in_common(page), Reverse(names))
        })?;
    let why = Suggested {
        pages: same_keystone(best),
        of: pages.len(),
    };
    Some((best.id, why))
}

#[cfg(test)]
mod tests {
    use oxward_ui::model::{RuneNames, RuneTree};

    use super::*;

    /// A page for your role with these runes, the keystone first and the last
    /// one from the second tree.
    fn page(id: u64, runes: [&str; 3]) -> RecommendedPage {
        let tree = |runes: &[&str]| RuneTree {
            name: "A tree".to_owned(),
            runes: runes.iter().map(|&rune| rune.to_owned()).collect(),
        };
        RecommendedPage {
            id,
            role: None,
            suggested: None,
            yours: false,
            names: RuneNames {
                main: tree(&runes[..2]),
                second: tree(&runes[2..]),
                // The same on every page, which must not count.
                shards: vec!["Health".to_owned()],
            },
        }
    }

    fn for_role(role: Position, page: RecommendedPage) -> RecommendedPage {
        RecommendedPage {
            role: Some(role),
            ..page
        }
    }

    /// What is suggested to a jungler, as the id, how many pages have the
    /// keystone, and of how many. Fails if that depends on the order.
    fn suggested(pages: &[RecommendedPage]) -> Option<(u64, usize, usize)> {
        suggested_to(&Position::Jungle, pages)
    }

    fn suggested_to(mine: &Position, pages: &[RecommendedPage]) -> Option<(u64, usize, usize)> {
        let ask = |pages: &[RecommendedPage]| {
            suggest(pages.iter(), mine).map(|(id, why)| (id, why.pages, why.of))
        };
        let answer = ask(pages);
        let mut turned = pages.to_vec();
        for _ in 0..pages.len() {
            turned.rotate_left(1);
            assert_eq!(ask(&turned), answer, "{turned:?}");
            let reversed: Vec<_> = turned.iter().rev().cloned().collect();
            assert_eq!(ask(&reversed), answer, "{reversed:?}");
        }
        answer
    }

    #[test]
    fn suggests_the_keystone_most_pages_have() {
        let pages = [
            page(1, ["Electrocute", "Cheap Shot", "Scorch"]),
            page(2, ["Conqueror", "Triumph", "Scorch"]),
            page(3, ["Conqueror", "Triumph", "Bone Plating"]),
        ];
        // The second one, as it also has a rune of the first.
        assert_eq!(suggested(&pages), Some((2, 2, 3)));

        let all = [
            page(1, ["Conqueror", "Triumph", "Scorch"]),
            page(2, ["Conqueror", "Triumph", "Bone Plating"]),
            page(3, ["Conqueror", "Alacrity", "Bone Plating"]),
        ];
        assert_eq!(suggested(&all), Some((2, 3, 3)));
    }

    #[test]
    fn equal_pages_give_the_same_one_every_time() {
        let pages = [
            page(7, ["Conqueror", "Triumph", "Scorch"]),
            page(8, ["Conqueror", "Triumph", "Bone Plating"]),
        ];
        assert_eq!(suggested(&pages), Some((8, 2, 2)));
    }

    #[test]
    fn suggests_nothing_without_a_majority() {
        let a = page(1, ["Electrocute", "Cheap Shot", "Scorch"]);
        let b = page(2, ["Conqueror", "Triumph", "Scorch"]);
        let c = page(3, ["Aftershock", "Demolish", "Scorch"]);
        assert_eq!(suggested(&[]), None);
        // Nothing to choose.
        assert_eq!(suggested(std::slice::from_ref(&a)), None);
        assert_eq!(suggested(&[a.clone(), b.clone()]), None);
        assert_eq!(suggested(&[a.clone(), b.clone(), c]), None);
        // Half of them is not most of them.
        let again = |id, page: &RecommendedPage| RecommendedPage { id, ..page.clone() };
        assert_eq!(suggested(&[again(4, &a), again(5, &b), a, b]), None);
    }

    #[test]
    fn pages_for_another_role_only_count_when_you_have_none() {
        let conqueror = |id, rune| page(id, ["Conqueror", rune, "Scorch"]);
        let electrocute = |id| page(id, ["Electrocute", "Cheap Shot", "Scorch"]);
        let top = |page| for_role(Position::Top, page);
        // Two for the jungle that don't agree, and one for top that would
        // settle it.
        let mixed = [conqueror(1, "Triumph"), electrocute(2), top(electrocute(3))];
        assert_eq!(suggested(&mixed), None);
        // Your champion isn't played in the jungle.
        let elsewhere = [
            top(conqueror(1, "Triumph")),
            top(conqueror(2, "Alacrity")),
            top(electrocute(3)),
        ];
        assert_eq!(suggested(&elsewhere), None);
        // Without roles, as in the Practice Tool, those are the pages to go by.
        let none = Position::None;
        assert_eq!(suggested_to(&none, &elsewhere), Some((2, 2, 3)));
    }
}
