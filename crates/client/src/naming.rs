//! Whether words name someone, read from what stands on either side of the name: a name's letters inside
//! another word, a path or an address name nobody, while a Korean honorific or particle may follow it.

use std::sync::LazyLock;

use regex::Regex;

/// The characters that join an ASCII word to the next in a path, an address or an identifier.
const JOINERS: [char; 7] = ['-', '_', '/', '\\', '.', '@', '#'];

/// The honorifics and titles that may follow a name in Hangul, each parted from the next by `|`.
pub const HONORIFICS: &str = "님|씨|형|형님|누나|누님|언니|오빠|선배|선생|쌤|군|양|쿤|짱|사원|주임|대리|과장|차장|부장|팀장|실장|이사|대표|사장|회장|교수|박사|매니저";

/// What may follow a name in Hangul: honorifics, a plural, then up to three particles.
static ENDING: LazyLock<Regex> = LazyLock::new(|| {
  let particle = [
    "은|는|이|가|을|를|의|에|에게|에게서|에서|께|께서|한테|한테서|더러|보고|와|과|하고|랑|이랑|도|만|까지|부터",
    "조차|마저|밖에|뿐|처럼|같이|보다|로|으로|로서|으로서|나|이나|라도|이라도|라고|이라고|라는|이라는|란|이란",
    "야|아|여|이여|네|다|이다|입니다|이에요|예요|이야|였다|이었다|인|인데|이고|이며|끼리|잖아|이잖아",
  ]
  .join("|");
  Regex::new(&format!("^(?:이)?(?:{HONORIFICS})*(?:들)?(?:{particle}){{0,3}}$")).expect("the pattern reads")
});

/// Whether `name` stands in `text` as a word of its own at least once, case aside.
pub fn says(text: &str, name: &str) -> bool {
  let text = text.to_lowercase();
  let name = name.trim().to_lowercase();
  let (Some(first), Some(last)) = (name.chars().next(), name.chars().next_back()) else {
    return false;
  };
  text.match_indices(&name).any(|(at, _)| {
    opens(&text[..at], first.is_ascii_alphanumeric())
      && closes(&text[at + name.len()..], last.is_ascii_alphanumeric())
  })
}

/// Whether a name may start after `before`; `joins` where the name starts with an ASCII letter or digit.
fn opens(before: &str, joins: bool) -> bool {
  let mut back = before.chars().rev();
  match back.next() {
    None => true,
    Some(c) if c.is_alphanumeric() => false,
    // A mention.
    Some('@') if joins => !back.next().is_some_and(char::is_alphanumeric),
    Some(c) if joins && JOINERS.contains(&c) => {
      back.next().is_some_and(|c| !c.is_ascii() && c.is_alphanumeric())
    }
    Some(_) => true,
  }
}

/// Whether a name may end before `after`; `joins` where the name ends with an ASCII letter or digit.
fn closes(after: &str, joins: bool) -> bool {
  let syllables = after.find(|c| !('가'..='힣').contains(&c)).unwrap_or(after.len());
  let (run, rest) = after.split_at(syllables);
  if !run.is_empty() {
    return ENDING.is_match(run) && !rest.starts_with(char::is_alphanumeric);
  }
  let mut next = rest.chars();
  match next.next() {
    None => true,
    Some(c) if c.is_alphanumeric() => false,
    Some(c) if joins && JOINERS.contains(&c) => !next.next().is_some_and(|c| c.is_ascii_alphanumeric()),
    Some(_) => true,
  }
}
