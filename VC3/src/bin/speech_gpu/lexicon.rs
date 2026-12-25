use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

macro_rules! pattern {
    ($expression:literal) => {{
        static REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new($expression).unwrap());
        &*REGEX
    }};
}

const ACTIONS: &[(&str, &str, &str)] = &[
    ("фокус|фокусим|фокусите|сфокусируйте", "HO", "Focus"),
    ("убейте|убей|убиваем|добейте|добей", "HO", "Kill"),
    ("помоги|помогите|помогаем", "H", "Help"),
    ("спасите|спаси", "H", "Save"),
    ("полечи|полечите|хильни|хильте", "H", "Heal"),
    ("атакуем|атакуйте|бейте|бей|нападаем на", "HO", "Attack"),
    ("защитите|защищаем|дефаем|дефайте", "HO", "Defend"),
    ("пушим|пушьте|пушим на", "O", "Push"),
    ("сломайте|ломаем|сносим|сломаем|снесите", "O", "Destroy"),
    (
        "заберите|заберем|берем|забираем|возьми|берите|идем на",
        "O",
        "Take",
    ),
    ("купи|купите|покупаем|возьмите", "I", "Buy"),
    ("используй|используйте|нажми|жми", "IA", "Use"),
    ("осторожно|берегись", "HOA", "Watch out for"),
];

const STATES: &[(&str, &str)] = &[
    ("справа", "on the right"),
    ("слева", "on the left"),
    ("на миду|на миде|мид|в центре", "mid"),
    ("за спиной|у нас за спиной|сзади|за нами", "behind us"),
    ("на базе", "at base"),
    ("без ульты|без ульта|без ультимейта", "no ult"),
    ("лоу|один хп|мало хп|на лоу", "low HP"),
    ("мертв|мертва|умер|умерла", "dead"),
    ("пропал|пропала|ушел|ушла", "missing"),
    ("на синей", "on blue"),
    ("на желтой", "on yellow"),
    ("на фиолетовой", "on purple"),
    ("полечи меня|хильни меня", "heal me"),
    ("помоги мне|помоги", "help me"),
    ("отходи", "fall back"),
];

fn after_prefix<'text>(text: &'text str, choices: &str) -> Option<&'text str> {
    choices
        .split('|')
        .find_map(|prefix| text.strip_prefix(prefix)?.strip_prefix(' '))
}

pub fn normalize(text: &str) -> String {
    let lowercase = text.to_lowercase().replace('ё', "е");
    pattern!("[^а-яa-z0-9]+")
        .replace_all(&lowercase, " ")
        .trim()
        .to_owned()
}

pub struct Lexicon<'data> {
    terms: HashMap<&'data str, (char, &'data str)>,
}

impl<'data> Lexicon<'data> {
    pub fn parse(data: &'data str) -> Self {
        let valid = pattern!(r"^[A-Za-z0-9][A-Za-z0-9 .,!?'-]{0,78}$");
        let terms = data
            .trim_start_matches('\u{feff}')
            .lines()
            .filter_map(|line| {
                let (category, rest) = line.split_once('\t')?;
                let (key, value) = rest.split_once('\t')?;
                if category.encode_utf16().count() != 1 || !valid.is_match(value) {
                    return None;
                }
                Some((key, (category.chars().next()?, value)))
            })
            .collect();
        Self { terms }
    }

    fn find(&self, text: &str, categories: &str) -> Option<String> {
        if let Some(&(category, value)) = self.terms.get(text)
            && categories.contains(category)
        {
            return Some(value.to_owned());
        }
        if categories.contains('H')
            && let Some((first, second)) = text.split_once(" и ")
            && let Some(('H', left)) = self.terms.get(first)
            && let Some(('H', right)) = self.terms.get(second)
        {
            return Some(format!("{left} and {right}"));
        }
        None
    }

    pub fn callout(&self, text: &str) -> Option<String> {
        let text = pattern!(r"\bсерый когот\b").replace_all(text, "серый коготь");
        let text = pattern!(r"\bшаг о?ход(а|у|ом|е|ы|ов)?\b").replace_all(&text, "шагоход$1");
        let text = pattern!(r"\bбе[зс] ?уль?т[аы]\b").replace_all(&text, "без ульты");
        let text = pattern!(r"\bувн([ауыое])\b").replace_all(&text, "урн$1");
        if let Some(exact) = self.find(&text, "HIOACT") {
            return Some(exact);
        }
        let text = after_prefix(&text, "давайте|давай|ребята|пожалуйста").unwrap_or(&text);
        for &(verbs, categories, action) in ACTIONS {
            if let Some(target) =
                after_prefix(text, verbs).and_then(|key| self.find(key, categories))
            {
                return Some(format!("{action} {target}!"));
            }
        }
        for &(phrases, state) in STATES {
            let key = phrases
                .split('|')
                .filter_map(|suffix| text.strip_suffix(suffix)?.strip_suffix(' '))
                .min_by_key(|prefix| prefix.len())
                .or_else(|| after_prefix(text, phrases));
            if let Some(hero) = key.and_then(|key| self.find(key, "H")) {
                return Some(format!("{hero} {state}!"));
            }
        }
        let ult = pattern!(r"^у (.+) (нет ульты|есть ульта|ульта готова)$").captures(text)?;
        let hero = self.find(&ult[1], "H")?;
        let state = if &ult[2] == "нет ульты" {
            "no ult"
        } else {
            "ult ready"
        };
        Some(format!("{hero} {state}!"))
    }

    pub fn hint(&self, text: &str) -> String {
        let game_context =
            pattern!(r"\b(?:ульт\w*|фокус\w*|ганк\w*|убей\w*|мид\w*|хп|линии|пуш\w*|килл\w*)\b")
                .is_match(text);
        let ambiguous = pattern!(
            r"^(?:семь|семи|тень|тени|тенью|мину|мина|мины|карман\w*|баба|ворон\w*|патрон\w*|мини)$"
        );
        let number = pattern!(r"семь (?:секунд|минут|тысяч|раз|душ|процент|метр)").is_match(text);
        let words: Vec<_> = text.split(' ').collect();
        let mut hits = Vec::new();
        let mut index = 0;
        while index < words.len() && hits.len() < 4 {
            let mut consumed = 1;
            for length in (1..=7.min(words.len() - index)).rev() {
                let part = words[index..index + length].join(" ");
                let Some(&(category, value)) = self.terms.get(part.as_str()) else {
                    continue;
                };
                if category == 'C' || (value == "Seven" && number) {
                    continue;
                }
                if length == 1
                    && (!"HIO".contains(category) || (!game_context && ambiguous.is_match(&part)))
                {
                    continue;
                }
                if !hits.contains(&value) {
                    hits.push(value);
                }
                consumed = length;
                break;
            }
            index += consumed;
        }
        hits.join(", ")
    }
}

pub fn correct_hero(english: String, russian: &str, samples: usize) -> String {
    let name = pattern!(r"(?i)\b(?:dream|dr[eё]m(?:a|u|om|na)?|dryom(?:a|u|om)?|rem)\b");
    let candidate = name.is_match(&english);
    if !candidate
        && (samples > 64_000
            || !pattern!(r"(?i)\b(?:right|left|mid|middle|behind)\b").is_match(&english))
    {
        return english;
    }
    if candidate && pattern!(r"(?i)^(?:(?:kill|focus|help|save|attack|protect|heal|stop|target) (?:the )?)?(?:Dream|Drem|Dryom|Rem)(?:[.,!? ]*|[, ]+(?:heal me|focus|without ult|no ult|on the (?:left|right)|is low|is dead|is here|is behind us)[.,!? ]*)$").is_match(&english) {
        if pattern!(r"(?i)^(?:Dream|Drem|Dryom|Rem) Focus\b").is_match(&english) {
            return "Focus Rem!".to_owned();
        }
        return name.replace_all(&english, "Rem").into_owned();
    }
    if !pattern!(r"\bдрем(?:а|у|ом|е)?\b").is_match(russian) {
        return english;
    }
    match russian {
        "дрем справа" => "Rem on the right!",
        "дрем слева" => "Rem on the left!",
        "дрем на миду" | "дрем на миде" | "дрем мид" => "Rem is mid!",
        "дрем у нас за спиной" | "дрем сзади" => "Rem behind us!",
        "фокус дрема" => "Focus Rem!",
        _ => {
            return pattern!(
                r"(?i)\b(?:(?:the|a) )?\b(?:dream|dr[eё]m(?:a|u|om|na)?|dryom(?:a|u|om)?|rem)\b"
            )
            .replace_all(&english, "Rem")
            .into_owned();
        }
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TERMS: &str = "\u{feff}H\tдрем\tRem\r\nH\tсемь\tSeven\nH\tсерый коготь\tGrey Talon\nO\tшагохода\tWalker\nO\tурну\tUrn\nI\tлинза\tLens\nI\tфокусная линза\tFocus Lens\nC\tфокус дрем\tTarget Rem\nA\tлечи\tHeal";

    #[test]
    fn validates_dictionary_and_keeps_last_valid_entry() {
        let lexicon = Lexicon::parse(
            "H\tгерой\tName\nH\tгерой\tReal-Name!\nH\tгерой\tInjected|text\nHI\tвраг\tEnemy\nH\tдруг\tA\tB",
        );
        assert_eq!(lexicon.terms.len(), 1);
        assert_eq!(lexicon.terms["герой"], ('H', "Real-Name!"));
    }

    #[test]
    fn matches_exact_calls_before_actions_and_restricts_targets() {
        let lexicon = Lexicon::parse(TERMS);
        for (input, expected) in [
            ("ФОКУС, Дрём!", "Target Rem"),
            (
                "Ребята, фокус Дрём и Серый Когот!",
                "Focus Rem and Grey Talon!",
            ),
            ("Сломайте шаг охода", "Destroy Walker!"),
            ("Заберите увну", "Take Urn!"),
            ("Дрём бесулта", "Rem no ult!"),
            ("Слева Дрём", "Rem on the left!"),
            ("Дрём у нас за спиной", "Rem behind us!"),
            ("У Дрём ульта готова", "Rem ult ready!"),
        ] {
            assert_eq!(
                lexicon.callout(&normalize(input)).as_deref(),
                Some(expected),
                "{input}"
            );
        }
        assert_eq!(lexicon.callout("купи дрем"), None);
    }

    #[test]
    fn prioritizes_long_unique_hints_and_filters_ambiguous_names() {
        let lexicon = Lexicon::parse(TERMS);
        assert_eq!(lexicon.hint("семь секунд до ульты"), "");
        assert_eq!(lexicon.hint("семь лечи"), "");
        assert_eq!(lexicon.hint("семь мид"), "Seven");
        assert_eq!(
            lexicon.hint("фокус дрем дрем фокусная линза урну шагохода семь"),
            "Rem, Focus Lens, Urn, Walker"
        );
    }

    #[test]
    fn corrects_rem_without_rewriting_unrelated_english() {
        assert_eq!(correct_hero("Dream focus".into(), "", 80_000), "Focus Rem!");
        assert_eq!(
            correct_hero("Look at the Dremu".into(), "вижу дрема", 80_000),
            "Look at Rem"
        );
        assert_eq!(
            correct_hero("Just a dream".into(), "сон", 10_000),
            "Just a dream"
        );
        assert_eq!(
            correct_hero("Right".into(), "дрем справа", 64_000),
            "Rem on the right!"
        );
        assert_eq!(correct_hero("Right".into(), "дрем справа", 64_001), "Right");
    }
}
