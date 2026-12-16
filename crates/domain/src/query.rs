//! Understanding what a person typed into search (design §7.4): everyday
//! Hinglish words, and how much they want to spend.

/// Hinglish words (with common spellings) and what they mean in English. The
/// first English word is the translation; the others are treated as the same
/// word in keyword search. Plurals are listed because Meilisearch matches
/// synonyms as whole words ("gulab" must find "Red roses").
pub const GLOSSARY: &[(&[&str], &[&str])] = &[
    (&["gulab"], &["rose", "roses"]),
    (&["phool", "phul"], &["flower", "flowers"]),
    (&["genda"], &["marigold", "marigolds"]),
    (&["mala", "haar"], &["garland", "garlands"]),
    (&["paudha", "paudhe"], &["plant", "plants"]),
    (&["kela", "kele"], &["banana", "bananas"]),
    (&["aam"], &["mango", "mangoes"]),
    (&["seb"], &["apple", "apples"]),
    (&["phal"], &["fruit", "fruits"]),
    (&["aloo", "alu"], &["potato", "potatoes"]),
    (&["pyaz", "pyaaz"], &["onion", "onions"]),
    (&["tamatar"], &["tomato", "tomatoes"]),
    (&["sabzi", "sabji"], &["vegetable", "vegetables"]),
    (&["doodh", "dudh"], &["milk"]),
    (&["dahi"], &["curd", "yogurt"]),
    (&["chai"], &["tea"]),
    (&["mithai"], &["sweet", "sweets"]),
    (&["meetha", "mitha"], &["sweet", "sweets"]),
    (&["namkeen"], &["snack", "snacks"]),
    (&["teekha", "tikha"], &["spicy"]),
    (&["roti"], &["chapati", "chapatis"]),
    (&["chawal"], &["rice"]),
    (&["daal"], &["dal", "lentils"]),
    (&["aata", "gehu", "gehun"], &["wheat", "atta", "flour"]),
    (&["murgi", "murg"], &["chicken"]),
    (&["machhli", "machli"], &["fish"]),
    (&["anda", "ande"], &["egg", "eggs"]),
    (&["khana"], &["food", "meal", "meals"]),
    (&["nashta"], &["breakfast"]),
    (&["tohfa", "tofa"], &["gift", "gifts"]),
    (&["janamdin", "janmdin"], &["birthday"]),
    (&["shaadi", "shadi"], &["wedding"]),
    (&["saalgirah", "salgirah"], &["anniversary"]),
    (&["pooja", "puja"], &["prayer", "puja"]),
    (&["diwali", "deepavali"], &["diwali"]),
    (&["mombatti"], &["candle", "candles"]),
    (&["khilona", "khilone"], &["toy", "toys"]),
    (&["kitab", "kitaab"], &["book", "books"]),
    (&["sabun"], &["soap", "soaps"]),
    (&["kapde", "kapda"], &["clothes"]),
    (&["dhone"], &["washing"]),
    (&["nahane"], &["bathing"]),
    (&["chhata", "chata"], &["umbrella", "umbrellas"]),
    (&["baarish", "barish"], &["rain"]),
    (&["bachche", "bacche", "bachcha"], &["children", "kids"]),
    (&["biwi", "patni"], &["wife"]),
    (&["pati"], &["husband"]),
    (&["maa", "mummy"], &["mother"]),
    (&["papa", "pitaji"], &["father"]),
    (&["behen"], &["sister"]),
    (&["bhai"], &["brother"]),
    (&["dost"], &["friend"]),
    (&["ghar"], &["home"]),
    (&["garam"], &["hot"]),
    (&["thanda", "thandi"], &["cold"]),
    (&["taaza", "taza"], &["fresh"]),
    (&["sasta", "saste", "sasti"], &["cheap"]),
    (&["gaana", "gaane"], &["music"]),
    (&["sunne"], &["listening"]),
];

/// Hinglish joining words that only confuse an English sentence.
const FILLER: &[&str] = &[
    "ke", "ka", "ki", "ko", "liye", "chahiye", "wala", "wali", "wale", "mujhe", "kuch", "hai",
    "karne", "se", "mein", "aur", "ek", "jaisa", "jaisi", "koi",
];

fn plain(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// Puts common Hinglish words into English, for the language model. A query
/// without any comes back exactly as typed.
pub fn to_english(query: &str) -> String {
    let words: Vec<String> = query.split_whitespace().map(plain).collect();
    let english = |w: &str| {
        GLOSSARY
            .iter()
            .find(|(hinglish, _)| hinglish.contains(&w))
            .and_then(|(_, english)| english.first().copied())
    };
    if !words.iter().any(|w| english(w).is_some()) {
        return query.to_owned();
    }
    words
        .iter()
        .filter(|w| !FILLER.contains(&w.as_str()))
        .map(|w| english(w).unwrap_or(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// What someone is willing to pay, in paise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Budget {
    pub min: Option<i64>,
    pub max: Option<i64>,
}

/// Takes a price limit out of a search: "gift under ₹500" → ("gift", up to
/// ₹500). Numbers that are sizes ("500 gram") or plain counts stay put.
pub fn split_budget(query: &str) -> (String, Budget) {
    let parts = read_parts(query);
    for at in 0..parts.len() {
        if let Some((used, budget)) = budget_at(&parts[at..]) {
            let rest: Vec<&str> = parts[..at]
                .iter()
                .chain(&parts[at + used..])
                .map(|p| p.raw.as_str())
                .collect();
            return (rest.join(" "), budget);
        }
    }
    (query.to_owned(), Budget::default())
}

enum Kind {
    /// Rupees, and whether they were written as money (₹, Rs, rupees, /-).
    Amount(i64, bool),
    Word(String),
}

struct Part {
    raw: String,
    kind: Kind,
}

impl Part {
    fn amount(&self) -> Option<(i64, bool)> {
        match self.kind {
            Kind::Amount(n, money) => Some((n, money)),
            Kind::Word(_) => None,
        }
    }

    fn is(&self, words: &[&str]) -> bool {
        matches!(&self.kind, Kind::Word(w) if words.contains(&w.as_str()))
    }
}

const CURRENCY: &[&str] = &[
    "₹",
    "rs",
    "inr",
    "rupee",
    "rupees",
    "rupaye",
    "rupay",
    "rupaiye",
    "रुपये",
    "रुपए",
    "रु",
];
const UNITS: &[&str] = &[
    "g", "gm", "gms", "gram", "grams", "kg", "kgs", "kilo", "ml", "l", "litre", "litres", "liter",
    "cm", "mm", "inch", "inches", "watt", "watts", "w", "pc", "pcs", "piece", "pieces", "pack",
    "packs", "stems", "minutes", "min", "km",
];
/// The dearest product allowed is ₹1,00,000; anything bigger isn't a budget.
const MOST_RUPEES: i64 = 100_000;

/// Reads `₹1,500`, `rs500`, `500/-` or `2k` as rupees.
fn amount(word: &str) -> Option<(i64, bool)> {
    let w = word.to_lowercase();
    let w = w.trim_end_matches([',', '.', '!', '?']);
    let bare = w
        .trim_start_matches('₹')
        .trim_start_matches("rs.")
        .trim_start_matches("rs")
        .trim_end_matches("/-");
    let money = bare.len() != w.len();
    let (digits, times) = match bare.strip_suffix('k') {
        Some(d) => (d, 1_000),
        None => (bare, 1),
    };
    let digits = digits.replace(',', "");
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n = digits.parse::<i64>().ok()?.checked_mul(times)?;
    (1..=MOST_RUPEES).contains(&n).then_some((n, money))
}

fn read_parts(query: &str) -> Vec<Part> {
    let mut words: Vec<String> = Vec::new();
    for w in query.split_whitespace() {
        // "₹200-₹500" is three words.
        match w.split_once(['-', '–']) {
            Some((a, b)) if amount(a).is_some() && amount(b).is_some() => {
                words.extend([a.to_owned(), "-".to_owned(), b.to_owned()]);
            }
            _ => words.push(w.to_owned()),
        }
    }
    let is_money = |w: &str| {
        let w = w.to_lowercase();
        CURRENCY.contains(&w.trim_end_matches(['.', ',']))
    };
    let mut parts: Vec<Part> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        // "Rs. 500" and "500 rupees" are one amount.
        let before = is_money(&words[i]) && words.get(i + 1).is_some_and(|w| amount(w).is_some());
        let at = if before { i + 1 } else { i };
        let Some((n, money)) = amount(&words[at]) else {
            parts.push(Part {
                raw: words[i].clone(),
                kind: Kind::Word(match words[i].as_str() {
                    "-" | "–" => "-".to_owned(),
                    w => plain(w),
                }),
            });
            i += 1;
            continue;
        };
        let after = words.get(at + 1).is_some_and(|w| is_money(w));
        let end = at + usize::from(after);
        let raw = words[i..=end].join(" ");
        let sized = words
            .get(end + 1)
            .is_some_and(|w| UNITS.contains(&plain(w).as_str()));
        let money = money || before || after;
        let kind = if sized && !money {
            Kind::Word(plain(&raw))
        } else {
            Kind::Amount(n, money)
        };
        parts.push(Part { raw, kind });
        i = end + 1;
    }
    parts
}

/// Reads a price limit starting exactly here, and how many parts it took.
fn budget_at(p: &[Part]) -> Option<(usize, Budget)> {
    let num = |i: usize| p.get(i).and_then(Part::amount);
    let word = |i: usize, any: &[&str]| p.get(i).is_some_and(|x| x.is(any));
    let up_to = |n: i64| Budget {
        min: None,
        max: Some(n * 100),
    };
    let from = |n: i64| Budget {
        min: Some(n * 100),
        max: None,
    };
    let range = |a: i64, b: i64| Budget {
        min: Some(a.min(b) * 100),
        max: Some(a.max(b) * 100),
    };
    if word(0, &["between"])
        && let (Some(a), Some(b)) = (num(1), num(3))
        && word(2, &["and", "to", "-"])
    {
        return Some((4, range(a.0, b.0)));
    }
    let lead = match () {
        () if word(0, &["under", "below", "within", "upto", "max", "maximum"]) => Some((1, true)),
        () if word(0, &["less"]) && word(1, &["than"]) => Some((2, true)),
        () if word(0, &["up"]) && word(1, &["to"]) => Some((2, true)),
        () if word(0, &["above", "over", "min", "minimum"]) => Some((1, false)),
        () if word(0, &["more"]) && word(1, &["than"]) => Some((2, false)),
        () => None,
    };
    if let Some((skip, most)) = lead {
        let (n, _) = num(skip)?;
        return Some((skip + 1, if most { up_to(n) } else { from(n) }));
    }
    let (a, a_money) = num(0)?;
    if let Some((b, b_money)) = num(2)
        && word(1, &["to", "-", "se", "से"])
    {
        let tak = word(3, &["tak", "तक"]);
        if a_money || b_money || tak {
            return Some((3 + usize::from(tak), range(a, b)));
        }
    }
    if word(1, &["tak", "तक"]) {
        return Some((2, up_to(a)));
    }
    if word(1, &["se", "से"]) && word(2, &["kam", "neeche", "कम", "नीचे"])
        || word(1, &["ke", "के"]) && word(2, &["andar", "neeche", "अंदर", "नीचे"])
    {
        return Some((3, up_to(a)));
    }
    if word(1, &["se", "से"]) && word(2, &["zyada", "upar", "jyada", "ज़्यादा", "ज्यादा", "ऊपर"])
    {
        return Some((3, from(a)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hinglish_becomes_english_and_the_rest_is_left_alone() {
        assert_eq!(to_english("janamdin ka tohfa"), "birthday gift");
        assert_eq!(to_english("Maa ke liye phool!"), "mother flower");
        assert_eq!(to_english("gehu ka aata"), "wheat wheat");
        for same in ["birthday gift", "पूजा के लिए फूल", "USB-C charger", "se", ""]
        {
            assert_eq!(to_english(same), same);
        }
    }

    #[test]
    fn every_glossary_word_is_listed_once() {
        let mut seen = std::collections::HashSet::new();
        for word in GLOSSARY.iter().flat_map(|(hinglish, _)| *hinglish) {
            assert!(seen.insert(word), "{word} is listed twice");
            assert_eq!(plain(word), **word);
        }
    }

    fn budget(q: &str) -> (String, Option<i64>, Option<i64>) {
        let (rest, b) = split_budget(q);
        (rest, b.min.map(|p| p / 100), b.max.map(|p| p / 100))
    }

    #[test]
    fn price_limits_are_understood() {
        for (q, rest, min, max) in [
            ("birthday gift under ₹500", "birthday gift", None, Some(500)),
            ("birthday gift under 500", "birthday gift", None, Some(500)),
            (
                "gift below Rs. 1,500 please",
                "gift please",
                None,
                Some(1500),
            ),
            ("cake less than 2k", "cake", None, Some(2000)),
            ("500 se kam tohfa", "tohfa", None, Some(500)),
            ("phool 300 rupaye tak", "phool", None, Some(300)),
            ("300 ke andar phool", "phool", None, Some(300)),
            ("flowers above 1000", "flowers", Some(1000), None),
            ("gift between 200 and 500", "gift", Some(200), Some(500)),
            ("gift ₹200 to ₹500", "gift", Some(200), Some(500)),
            ("gift ₹200-₹500", "gift", Some(200), Some(500)),
            ("200 se 500 tak ka gift", "ka gift", Some(200), Some(500)),
            ("gift between 500 and 200", "gift", Some(200), Some(500)),
            ("under ₹500", "", None, Some(500)),
            (
                "₹500 तक जन्मदिन का तोहफ़ा",
                "जन्मदिन का तोहफ़ा",
                None,
                Some(500),
            ),
            ("500 रुपये से कम फूल", "फूल", None, Some(500)),
            ("200 से 500 तक केक", "केक", Some(200), Some(500)),
            ("500 के अंदर केक", "केक", None, Some(500)),
        ] {
            assert_eq!(budget(q), (rest.to_owned(), min, max), "{q}");
        }
    }

    #[test]
    fn other_numbers_are_not_prices() {
        for q in [
            "500 gram atta",
            "atta under 5 kg",
            "box of 6 cupcakes",
            "roses 12 stems",
            "25 watt charger",
            "under the sea cake",
            "99999999999999999999 under",
            "under 0",
        ] {
            assert_eq!(budget(q), (q.to_owned(), None, None), "{q}");
        }
    }
}
