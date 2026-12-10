//! Affichage de l'arabe dans egui.
//!
//! egui 0.33 ne fait ni mise en forme complexe ni bidi : le texte arabe
//! « brut » s'afficherait en lettres isolées et dans l'ordre logique
//! (inversé visuellement). Ce module convertit le texte arabe en **formes
//! de présentation Unicode** (U+FE70..U+FEFF) — lettres connectées — et
//! inverse les segments arabes pour l'affichage de droite à gauche.
//! La police de repli (Amiri) contient ces formes.

/// Point de code arabe ?
fn is_arabic_char(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

/// La chaîne contient-elle des lettres arabes ?
pub fn has_arabic(s: &str) -> bool {
    s.chars().any(is_arabic_char)
}

/// Classes de jonction : la lettre peut-elle se connecter à la lettre
/// suivante (dual) / uniquement à la précédente (droite) ?
#[derive(Clone, Copy, PartialEq)]
enum Join {
    Non,
    Right,
    Dual,
}

/// (isolée, finale, initiale, médiane) en formes de présentation
fn forms(c: char) -> Option<(u32, u32, u32, u32)> {
    use Join::*;
    // Lettre : code de base, classe de jonction
    let (base, join) = match c {
        '\u{0621}' => (0xFE80, Right), // ء
        '\u{0622}' => (0xFE81, Right), // آ
        '\u{0623}' => (0xFE83, Right), // أ
        '\u{0624}' => (0xFE85, Right), // ؤ
        '\u{0625}' => (0xFE87, Right), // إ
        '\u{0626}' => (0xFE89, Dual),  // ئ
        '\u{0627}' => (0xFE8D, Right), // ا
        '\u{0628}' => (0xFE8F, Dual),  // ب
        '\u{0629}' => (0xFE93, Right), // ة
        '\u{062A}' => (0xFE95, Dual),  // ت
        '\u{062B}' => (0xFE99, Dual),  // ث
        '\u{062C}' => (0xFE9D, Dual),  // ج
        '\u{062D}' => (0xFEA1, Dual),  // ح
        '\u{062E}' => (0xFEA5, Dual),  // خ
        '\u{062F}' => (0xFEA9, Right), // د
        '\u{0630}' => (0xFEAB, Right), // ذ
        '\u{0631}' => (0xFEAD, Right), // ر
        '\u{0632}' => (0xFEAF, Right), // ز
        '\u{0633}' => (0xFEB1, Dual),  // س
        '\u{0634}' => (0xFEB5, Dual),  // ش
        '\u{0635}' => (0xFEB9, Dual),  // ص
        '\u{0636}' => (0xFEBD, Dual),  // ض
        '\u{0637}' => (0xFEC1, Dual),  // ط
        '\u{0638}' => (0xFEC5, Dual),  // ظ
        '\u{0639}' => (0xFEC9, Dual),  // ع
        '\u{063A}' => (0xFECD, Dual),  // غ
        '\u{0641}' => (0xFED1, Dual),  // ف
        '\u{0642}' => (0xFED5, Dual),  // ق
        '\u{0643}' => (0xFED9, Dual),  // ك
        '\u{0644}' => (0xFEDD, Dual),  // ل
        '\u{0645}' => (0xFEE1, Dual),  // م
        '\u{0646}' => (0xFEE5, Dual),  // ن
        '\u{0647}' => (0xFEE9, Dual),  // ه
        '\u{0648}' => (0xFEED, Right), // و
        '\u{0649}' => (0xFEEF, Right), // ى
        '\u{064A}' => (0xFEF1, Dual),  // ي
        // Lettres étendues courantes (classées dual par prudence sauf
        // celles visiblement « droites »)
        '\u{0671}' => (0xFB50, Right), // ٱ
        '\u{0679}' => (0xFB66, Dual),  // ٹ
        '\u{067E}' => (0xFB56, Dual),  // پ
        '\u{0686}' => (0xFB7A, Dual),  // چ
        '\u{0698}' => (0xFB8A, Right), // ژ
        '\u{06A9}' => (0xFB8E, Dual),  // ک
        '\u{06AF}' => (0xFB92, Dual),  // گ
        '\u{06CC}' => (0xFBFC, Dual),  // ی
        _ => return None,
    };
    let _ = join;
    // Si la lettre n'a qu'une forme (isolée=finale), initial/médial = 0
    Some(match c {
        '\u{0621}' | '\u{0622}' | '\u{0623}' | '\u{0624}' | '\u{0625}' | '\u{0627}'
        | '\u{0629}' | '\u{062F}' | '\u{0630}' | '\u{0631}' | '\u{0632}' | '\u{0648}'
        | '\u{0649}' => (base, base + 1, 0, 0),
        _ => (base, base + 1, base + 2, base + 3),
    })
}

fn join_class(c: char) -> Join {
    match c {
        '\u{0621}' | '\u{0622}' | '\u{0623}' | '\u{0624}' | '\u{0625}' | '\u{0627}'
        | '\u{0629}' | '\u{062F}' | '\u{0630}' | '\u{0631}' | '\u{0632}' | '\u{0648}'
        | '\u{0649}' => Join::Right,
        '\u{0626}' | '\u{0628}' | '\u{062A}' | '\u{062B}' | '\u{062C}' | '\u{062D}'
        | '\u{062E}' | '\u{0633}' | '\u{0634}' | '\u{0635}' | '\u{0636}' | '\u{0637}'
        | '\u{0638}' | '\u{0639}' | '\u{063A}' | '\u{0641}' | '\u{0642}' | '\u{0643}'
        | '\u{0644}' | '\u{0645}' | '\u{0646}' | '\u{0647}' | '\u{064A}' => Join::Dual,
        '\u{0679}' | '\u{067E}' | '\u{0686}' | '\u{06A9}' | '\u{06AF}' | '\u{06CC}' => Join::Dual,
        _ => Join::Non,
    }
}

/// Remodele un segment arabe : formes de présentation + ordre visuel RTL.
fn shape_run(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out: Vec<char> = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let c = chars[i];
        // Ligature lam + alef
        if c == '\u{0644}'
            && i + 1 < n
            && matches!(
                chars[i + 1],
                '\u{0622}' | '\u{0623}' | '\u{0625}' | '\u{0627}'
            )
        {
            let prev_connect = i > 0 && join_class(chars[i - 1]) == Join::Dual;
            let lig = match chars[i + 1] {
                '\u{0622}' => {
                    if prev_connect {
                        0xFEF6
                    } else {
                        0xFEF5
                    }
                }
                '\u{0623}' => {
                    if prev_connect {
                        0xFEF8
                    } else {
                        0xFEF7
                    }
                }
                '\u{0625}' => {
                    if prev_connect {
                        0xFEFA
                    } else {
                        0xFEF9
                    }
                }
                _ => {
                    if prev_connect {
                        0xFEFC
                    } else {
                        0xFEFB
                    }
                }
            };
            out.push(char::from_u32(lig).unwrap_or('\u{FEFB}'));
            i += 2;
            continue;
        }
        if let Some((iso, fin, init, med)) = forms(c) {
            let join_prev = i > 0 && join_class(chars[i - 1]) == Join::Dual;
            let join_next = join_class(c) == Join::Dual
                && i + 1 < n
                && matches!(join_class(chars[i + 1]), Join::Dual | Join::Right);
            let code = if join_prev && join_next && med != 0 {
                med
            } else if join_prev && fin != 0 {
                fin
            } else if join_next && init != 0 {
                init
            } else {
                iso
            };
            out.push(char::from_u32(code).unwrap_or(c));
        } else {
            out.push(c);
        }
        i += 1;
    }
    // Ordre visuel : de droite à gauche
    out.reverse();
    // Les parenthèses s'affichent en miroir dans un contexte RTL
    for c in &mut out {
        if is_bracket(*c) {
            *c = match *c {
                '(' => ')',
                ')' => '(',
                '[' => ']',
                ']' => '[',
                '{' => '}',
                '}' => '{',
                other => other,
            };
        }
    }
    out.into_iter().collect()
}

/// Prépare une chaîne contenant de l'arabe pour l'affichage dans egui :
/// lettres connectées (formes de présentation) et segments arabes inversés.
/// Les segments non arabes (latin, chiffres) restent en ordre normal.
/// Parenthèses / crochets : à lier au segment arabe (miroir en RTL)
fn is_bracket(c: char) -> bool {
    matches!(c, '(' | ')' | '[' | ']' | '{' | '}')
}

pub fn shaped(s: &str) -> String {
    if !has_arabic(s) {
        return s.to_string();
    }
    // Déjà mis en forme (formes de présentation présentes) : ne rien refaire,
    // l'opération doit être idempotente.
    if s.chars()
        .any(|c| matches!(c as u32, 0xFB50..=0xFDFF | 0xFE70..=0xFEFF))
    {
        return s.to_string();
    }
    // Découpage en segments : arabe / autre. Les espaces restent attachées
    // au segment précédent.
    let mut segs: Vec<(bool, String)> = Vec::new(); // (contient de l'arabe, texte)
                                                    // Direction de base : celle du premier caractère fort
    let base_rtl = s
        .chars()
        .find(|c| is_arabic_char(*c) || c.is_ascii_alphabetic())
        .map(is_arabic_char)
        .unwrap_or(false);
    for c in s.chars() {
        // En base RTL, les parenthèses appartiennent au segment arabe (miroir)
        let ar = (is_arabic_char(c) && c != ' ') || (base_rtl && is_bracket(c));
        match segs.last_mut() {
            Some((was_ar, txt)) if *was_ar == ar => txt.push(c),
            _ => segs.push((ar, c.to_string())),
        }
    }
    if base_rtl {
        segs.reverse();
    }
    for (ar, txt) in &mut segs {
        if *ar {
            *txt = shape_run(txt);
        }
    }
    segs.into_iter().map(|(_, t)| t).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formes_de_presentation() {
        // « سلام » : si (initial) + la (ligature lam-alef) + م (final), inversé
        let s = shaped("سلام");
        let codes: Vec<u32> = s.chars().map(|c| c as u32).collect();
        // Visuel de gauche à droite : م final, ligature lam-alef, si initial
        assert_eq!(codes, vec![0xFEE1, 0xFEFC, 0xFEB3], "{s:?}");
    }

    #[test]
    fn lettres_connectees_et_melange() {
        // Deux bāt consécutifs : le premier initial, le second final
        let s = shaped("باب");
        let codes: Vec<u32> = s.chars().map(|c| c as u32).collect();
        // Visuel : ب final, ا, ب initial
        assert_eq!(codes, vec![0xFE8F, 0xFE8E, 0xFE91], "{s:?}");
        // Le latin et les chiffres ne changent pas
        assert_eq!(shaped("abc 123"), "abc 123");
        // Phrase commençant par l'arabe -> base RTL : les chiffres passent
        // à gauche, le segment arabe reste lisible de droite à gauche
        let s = shaped("عدد 12");
        assert!(s.trim_start().starts_with("12"), "{s:?}");
        // Ordre des mots inversé aussi : «مدرسة الباهية» s'affiche
        // الباهية (gauche) puis مدرسة (droite)
        let s = shaped("مدرسة الباهية");
        // = shaped(mot 2) + espace + shaped(mot 1) : l'ordre des mots est inversé
        assert_eq!(
            s,
            format!("{} {}", shaped("الباهية"), shaped("مدرسة")),
            "{s:?}"
        );
        // Latin d'abord -> base LTR : le latin reste à gauche
        let s = shaped("abc عدد");
        assert!(s.starts_with("abc"), "{s:?}");
    }

    #[test]
    fn vide_et_sans_arabe() {
        assert_eq!(shaped(""), "");
        assert_eq!(shaped("École élémentaire"), "École élémentaire");
    }
}

#[test]
fn idempotent_et_parentheses() {
    let s = "آسفي (البابية)";
    let once = shaped(s);
    // Idempotent : remettre en forme un texte déjà formé ne le change pas
    assert_eq!(
        shaped(&once),
        once,
        "shaped doit être idempotent : {once:?}"
    );
    // Les parenthèses collent au mot : pas d'espace entre « ( » et le mot
    let once_nospace: String = once.chars().filter(|c| !c.is_whitespace()).collect();
    let left = once_nospace.chars().next().unwrap();
    assert!(left == '(' || left == ')' || left == '\u{FE93}', "{once:?}");
    assert!(
        !once_nospace.contains("(\u{FE8D}"),
        "parenthèse collée attendue : {once:?}"
    );
}
