//! Line icons, drawn on a 24-unit grid with the stroke from `.icon` in
//! `style.css`, so they take the colour of the text around them.

use leptos::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Home,
    Search,
    Bag,
    Bell,
    Friends,
    Store,
    Plus,
    Arrow,
    Fruit,
    Leaf,
    Flower,
    Milk,
    Grain,
    Chili,
    Bread,
    Spray,
}

impl Icon {
    fn paths(self) -> &'static str {
        match self {
            Icon::Home => r#"<path d="M3 11l9-7 9 7"/><path d="M5 10v10h5v-6h4v6h5V10"/>"#,
            Icon::Search => r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>"#,
            Icon::Bag => r#"<path d="M5 8h14l-1 12H6z"/><path d="M9 8a3 3 0 0 1 6 0"/>"#,
            Icon::Bell => {
                r#"<path d="M6 16v-5a6 6 0 0 1 12 0v5l2 2H4z"/><path d="M10 20a2 2 0 0 0 4 0"/>"#
            }
            Icon::Friends => {
                r#"<circle cx="9" cy="8" r="3.5"/><path d="M2.5 20a6.5 6.5 0 0 1 13 0"/><path d="M16 4.6a3.5 3.5 0 0 1 0 6.8"/><path d="M18 14.3a6.5 6.5 0 0 1 3.5 5.7"/>"#
            }
            Icon::Store => {
                r#"<path d="M4 9l1.5-5h13L20 9"/><path d="M5 10v10h14V10"/><path d="M4 9a2.7 2.7 0 0 0 5.3 0 2.7 2.7 0 0 0 5.4 0 2.7 2.7 0 0 0 5.3 0"/><path d="M10 20v-5h4v5"/>"#
            }
            Icon::Plus => r#"<path d="M12 5v14M5 12h14"/>"#,
            Icon::Arrow => r#"<path d="M5 12h14M13 6l6 6-6 6"/>"#,
            Icon::Fruit => {
                r#"<path d="M12 7.5c-3.5-2-7.5.5-7 5.5.5 4.5 3.5 8 7 7 3.5 1 6.5-2.5 7-7 .5-5-3.5-7.5-7-5.5z"/><path d="M12 7.5c0-2 1-3.5 3-4.5"/>"#
            }
            Icon::Leaf => {
                r#"<path d="M5 19c0-8 5-14 15-14 0 10-6 15-14 15"/><path d="M5 19l8-8"/>"#
            }
            Icon::Flower => {
                r#"<circle cx="12" cy="9" r="2.2"/><path d="M12 6.8C11 3 13 3 12 6.8zM14.2 9c3.8-1 3.8 1 0 0zM12 11.2c1 3.8-1 3.8 0 0zM9.8 9C6 10 6 8 9.8 9z"/><circle cx="12" cy="9" r="5.5"/><path d="M12 14.5V21M12 18c-2-2-4-2-5-1.5M12 18c2-2 4-2 5-1.5"/>"#
            }
            Icon::Milk => r#"<path d="M9 3h6v3l2 3v12H7V9l2-3z"/><path d="M7 13h10"/>"#,
            Icon::Grain => {
                r#"<path d="M12 21V7"/><path d="M12 11c-3 0-4-2-4-4 3 0 4 2 4 4zm0 0c3 0 4-2 4-4-3 0-4 2-4 4zm0 5c-3 0-4-2-4-4 3 0 4 2 4 4zm0 0c3 0 4-2 4-4-3 0-4 2-4 4zM12 7c-1-1-1-3 0-4 1 1 1 3 0 4z"/>"#
            }
            Icon::Chili => {
                r#"<path d="M15 8c3 1 4 4 3 7-2 4-8 7-13 6 5-2 7-6 8-10 .3-1.5 1-3 2-3z"/><path d="M15 8c0-2 1-4 3-5"/>"#
            }
            Icon::Bread => {
                r#"<path d="M5 12a3 3 0 0 1-1-5c2-2 6-3 8-3s6 1 8 3a3 3 0 0 1-1 5v8H5z"/><path d="M9 12v4M15 12v4"/>"#
            }
            Icon::Spray => {
                r#"<path d="M8 3h5v4H8z"/><path d="M13 5h3"/><path d="M7 7h7l1 14H6z"/><path d="M18 3v.01M20 5v.01M18 7v.01"/>"#
            }
        }
    }
}

/// A picture for a product without a photo: the aisle its name suggests,
/// on that aisle's colours. Words in English and Hinglish.
pub fn for_product(title: &str) -> (Icon, &'static str) {
    const AISLES: [(Icon, &str, &[&str]); 8] = [
        (
            Icon::Fruit,
            "background:#ffe7d6;color:#c2410c",
            &[
                "mango",
                "aam",
                "apple",
                "seb",
                "banana",
                "kela",
                "grape",
                "angoor",
                "berry",
                "berries",
                "orange",
                "santra",
                "papaya",
                "guava",
                "pomegranate",
                "anar",
                "fruit",
                "phal",
                "melon",
            ],
        ),
        (
            Icon::Leaf,
            "background:#ddf4e4;color:#15803d",
            &[
                "potato",
                "aloo",
                "onion",
                "pyaz",
                "tomato",
                "tamatar",
                "spinach",
                "palak",
                "bhindi",
                "gobi",
                "carrot",
                "gajar",
                "vegetable",
                "sabzi",
                "coriander",
                "dhaniya",
                "methi",
                "peas",
                "matar",
            ],
        ),
        (
            Icon::Flower,
            "background:#ffe1ec;color:#be185d",
            &[
                "rose", "gulab", "marigold", "genda", "flower", "phool", "lily", "jasmine",
                "mogra", "garland", "mala", "bouquet",
            ],
        ),
        (
            Icon::Milk,
            "background:#e3eeff;color:#1d4ed8",
            &[
                "milk", "doodh", "curd", "dahi", "paneer", "butter", "makhan", "ghee", "cheese",
                "lassi", "cream",
            ],
        ),
        (
            Icon::Grain,
            "background:#fff3c4;color:#a16207",
            &[
                "rice", "chawal", "atta", "flour", "dal", "wheat", "gehu", "poha", "rava", "sooji",
                "besan", "millet",
            ],
        ),
        (
            Icon::Chili,
            "background:#ffe3de;color:#b91c1c",
            &[
                "chilli", "chili", "mirch", "masala", "haldi", "turmeric", "jeera", "cumin",
                "spice", "garam", "pepper", "elaichi",
            ],
        ),
        (
            Icon::Bread,
            "background:#f5e9da;color:#92400e",
            &[
                "bread", "pav", "cake", "biscuit", "cookie", "rusk", "bun", "toast", "bakery",
            ],
        ),
        (
            Icon::Spray,
            "background:#ece7ff;color:#6d28d9",
            &[
                "soap",
                "detergent",
                "cleaner",
                "phenyl",
                "shampoo",
                "brush",
                "mop",
                "dishwash",
                "tissue",
            ],
        ),
    ];
    let title = title.to_lowercase();
    AISLES
        .iter()
        .find(|(_, _, words)| words.iter().any(|w| title.contains(w)))
        .map_or(
            (Icon::Bag, "background:#e6eeff;color:#1d4ed8"),
            |(icon, tone, _)| (*icon, *tone),
        )
}

/// A decorative icon: the words next to it say what it means.
#[component]
pub fn Glyph(icon: Icon) -> impl IntoView {
    view! { <svg class="icon" viewBox="0 0 24 24" aria-hidden="true" inner_html=icon.paths()></svg> }
}

#[cfg(test)]
mod tests {
    use super::{Icon, for_product};

    #[test]
    fn products_get_their_aisle_picture() {
        assert_eq!(for_product("Gulab, red (dozen)").0, Icon::Flower);
        assert_eq!(for_product("Amul Doodh 500 ml").0, Icon::Milk);
        assert_eq!(for_product("Alphonso MANGO").0, Icon::Fruit);
        assert_eq!(for_product("Strawberries").0, Icon::Fruit);
        assert_eq!(for_product("Aloo 1 kg").0, Icon::Leaf);
        // Anything else still gets a picture, never a blank.
        assert_eq!(for_product("Steel tiffin").0, Icon::Bag);
    }
}
