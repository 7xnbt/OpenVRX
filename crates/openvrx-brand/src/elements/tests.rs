//! Tests of the element styles.

use super::catalogue::INFOS;
use crate::color::Rgb;
use super::*;

#[test]
fn every_element_has_a_name_of_its_own_and_something_to_change() {
    let mut keys: Vec<&str> = Element::ALL.iter().map(|e| e.info().key).collect();
    assert_eq!(keys.len(), INFOS.len());
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), INFOS.len(), "two elements have the same name");
    for element in Element::ALL {
        let info = element.info();
        assert_eq!(Element::from_key(info.key), Some(*element));
        assert!(!info.props.is_empty(), "{} has nothing to change", info.key);
        assert!(info.key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{} needs quotes in TOML", info.key);
        for (prop, value) in info.stock {
            assert!(info.props.contains(prop), "{}: a stock value for {prop:?}, which it doesn't follow", info.key);
            let range = prop.range().expect("stock values are numbers");
            assert!(range.contains(value), "{}: {prop:?} {value} is outside {range:?}", info.key);
        }
    }
}

#[test]
fn paints_are_written_as_people_read_them() {
    for (text, paint) in [
        ("#C1DAD6", Paint::fixed(Rgb(0xC1, 0xDA, 0xD6))),
        ("#C1DAD680", Paint { source: Source::Fixed(Rgb(0xC1, 0xDA, 0xD6)), alpha: 0x80 }),
        ("accent", Paint::role(Role::Accent)),
        ("dim_text 40%", Paint::role(Role::DimText).with_opacity(0.4)),
    ] {
        assert_eq!(Paint::parse(text), Some(paint), "{text}");
        assert_eq!(paint.to_string(), text);
    }
    assert_eq!(Paint::parse("  Sky   50% "), Some(Paint::role(Role::Sky).with_opacity(0.5)));
    for bad in ["", "#12345", "#+12345", "#1234567", "accentx", "accent 140%", "accent 40", "accent 40% more", "#GGGGGG"] {
        assert_eq!(Paint::parse(bad), None, "{bad:?}");
    }
    for role in Role::ALL {
        assert_eq!(Role::from_key(role.key()), Some(role));
    }
}

#[test]
fn styles_survive_a_file_and_leave_out_what_is_stock() {
    let mut elements = Elements::default();
    elements.edit(Element::ButtonPrimary, |s| {
        s.fill = Some(Paint::role(Role::Sand));
        s.corner = Some(4.0);
        s.font = Some(Weight::Bold);
    });
    elements.edit(Element::CardSubtitle, |s| s.hidden = Some(true));
    elements.edit(Element::Card, |s| s.corner = Some(3.0));
    elements.edit(Element::Card, |s| s.corner = None);
    let text = toml::to_string(&elements).expect("written");
    assert!(text.contains("[button_primary]") && !text.contains("card]"), "{text}");
    assert_eq!(toml::from_str::<Elements>(&text).expect("read"), elements);
    assert_eq!(elements.changed().collect::<Vec<_>>(), [Element::CardSubtitle, Element::ButtonPrimary]);
}

#[test]
fn what_an_element_does_not_follow_is_not_kept() {
    let mut elements = Elements::default();
    // The page change has nothing but an animation.
    elements.edit(Element::PageChange, |s| s.fill = Some(Paint::role(Role::Bad)));
    assert!(elements.is_empty());
}

#[test]
fn wild_numbers_are_brought_into_range_one_by_one() {
    let text = "[card]\ncorner = 900.0\nshadow = nan\npadding = 1.5\n[future_thing]\nsize = 3.0\n";
    let mut elements: Elements = toml::from_str(text).expect("read");
    elements.sanitize();
    let card = elements.get(Element::Card);
    assert_eq!((card.corner, card.shadow, card.padding), (Some(40.0), None, Some(1.5)));
    assert_eq!(elements.unknown().collect::<Vec<_>>(), ["future_thing"], "kept for the version that knows it");
    assert!(toml::from_str::<Elements>("[card]\ncorners = 3.0\n").is_err(), "a misspelt value is reported, not ignored");
}

#[test]
fn resetting_a_group_leaves_the_others() {
    let mut elements = Elements::default();
    elements.edit(Element::Card, |s| s.corner = Some(2.0));
    elements.edit(Element::DashBar, |s| s.corner = Some(2.0));
    elements.reset(|e| e.info().area == Area::Dashboard);
    assert_eq!(elements.changed().collect::<Vec<_>>(), [Element::Card]);
}
