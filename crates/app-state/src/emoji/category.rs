//! Emoji groups for browsing. The emoji table is in Unicode (CLDR) group order,
//! so each group starts at a known first glyph and runs to the next one.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Smileys,
    People,
    Animals,
    Food,
    Travel,
    Activities,
    Objects,
    Symbols,
    Flags,
}

impl Category {
    pub const ALL: [Category; 9] = [
        Category::Smileys,
        Category::People,
        Category::Animals,
        Category::Food,
        Category::Travel,
        Category::Activities,
        Category::Objects,
        Category::Symbols,
        Category::Flags,
    ];

    /// First glyph of the group in Unicode order.
    fn first(self) -> &'static str {
        match self {
            Category::Smileys => "😀",
            Category::People => "👋",
            Category::Animals => "🐵",
            Category::Food => "🍇",
            Category::Travel => "🌍",
            Category::Activities => "🎃",
            Category::Objects => "👓",
            Category::Symbols => "🏧",
            Category::Flags => "🏁",
        }
    }

    /// Glyph shown on the category's tab.
    pub fn icon(self) -> &'static str {
        match self {
            Category::Smileys => "😀",
            Category::People => "👋",
            Category::Animals => "🐶",
            Category::Food => "🍔",
            Category::Travel => "🚗",
            Category::Activities => "⚽\u{FE0F}",
            Category::Objects => "💡",
            Category::Symbols => "🔣",
            Category::Flags => "🏁",
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Category::Smileys => "reactions.category_smileys",
            Category::People => "reactions.category_people",
            Category::Animals => "reactions.category_animals",
            Category::Food => "reactions.category_food",
            Category::Travel => "reactions.category_travel",
            Category::Activities => "reactions.category_activities",
            Category::Objects => "reactions.category_objects",
            Category::Symbols => "reactions.category_symbols",
            Category::Flags => "reactions.category_flags",
        }
    }
}

/// Split glyphs in table order into the categories. A glyph before the first
/// category start goes to the first category; a missing start leaves that
/// category empty and its glyphs in the one before.
pub fn group<'a>(glyphs: impl IntoIterator<Item = &'a str>) -> Vec<(Category, Vec<&'a str>)> {
    let mut groups: Vec<(Category, Vec<&'a str>)> = Category::ALL
        .iter()
        .map(|category| (*category, Vec::new()))
        .collect();
    let mut current = 0;
    for glyph in glyphs {
        if let Some(next) = Category::ALL[current..]
            .iter()
            .position(|category| category.first() == glyph)
        {
            current += next;
        }
        groups[current].1.push(glyph);
    }
    groups
}

/// All built-in emoji by category, in table order.
pub fn grouped() -> Vec<(Category, Vec<&'static str>)> {
    group(super::glyphs())
}

#[cfg(test)]
mod tests {
    use super::{Category, group};

    #[test]
    fn glyphs_split_at_each_category_start() {
        let glyphs = [
            "😀", "😂", "👋", "🐵", "🐶", "🍇", "🌍", "🎃", "👓", "🏧", "🏁", "🇨🇿",
        ];
        let groups = group(glyphs);
        let sizes: Vec<_> = groups.iter().map(|(_, glyphs)| glyphs.len()).collect();
        assert_eq!(sizes, [2, 1, 2, 1, 1, 1, 1, 1, 2]);
        assert_eq!(groups[2], (Category::Animals, vec!["🐵", "🐶"]));
        assert_eq!(groups[8], (Category::Flags, vec!["🏁", "🇨🇿"]));
    }

    #[test]
    fn a_start_glyph_never_moves_back_to_an_earlier_category() {
        let groups = group(["😀", "🐵", "😀", "👋"]);
        assert_eq!(groups[0].1, ["😀"]);
        assert_eq!(groups[1].1, Vec::<&str>::new());
        assert_eq!(groups[2].1, ["🐵", "😀", "👋"]);
    }

    #[test]
    fn the_emoji_table_fills_every_category_in_order() {
        for language in ["en", "de"] {
            let glyphs = super::super::index(language)
                .iter()
                .map(|emoji| emoji.glyph);
            let groups = group(glyphs);
            let total: usize = groups.iter().map(|(_, glyphs)| glyphs.len()).sum();
            assert_eq!(total, super::super::index(language).len());
            for (category, glyphs) in &groups {
                assert_eq!(glyphs.first(), Some(&category.first()), "{category:?}");
            }
            let find = |glyph| {
                groups
                    .iter()
                    .find(|(_, glyphs)| glyphs.contains(&glyph))
                    .map(|(category, _)| *category)
            };
            assert_eq!(find("😂"), Some(Category::Smileys));
            assert_eq!(find("👍"), Some(Category::People));
            assert_eq!(find("🐶"), Some(Category::Animals));
            assert_eq!(find("☕\u{FE0F}"), Some(Category::Food));
            assert_eq!(find("🚗"), Some(Category::Travel));
            assert_eq!(find("⚽\u{FE0F}"), Some(Category::Activities));
            assert_eq!(find("💡"), Some(Category::Objects));
            assert_eq!(find("✅\u{FE0F}"), Some(Category::Symbols));
            assert_eq!(find("🇨🇿"), Some(Category::Flags));
        }
    }

    #[test]
    fn every_tab_icon_is_in_its_own_category() {
        let groups = group(super::super::index("en").iter().map(|emoji| emoji.glyph));
        for (category, glyphs) in &groups {
            assert!(glyphs.contains(&category.icon()), "{category:?}");
        }
    }
}
