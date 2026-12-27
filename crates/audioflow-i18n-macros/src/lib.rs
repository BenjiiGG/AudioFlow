//! `tr!` and `trf!`: the text is written in Spanish where it is used, and each
//! catalog in `i18n/` maps it to another language. The translation is chosen
//! when the program runs but checked when it is compiled: `trf!` hands every
//! version to `format!`, so a wrong placeholder does not build.

use std::collections::HashMap;
use std::sync::OnceLock;

use proc_macro::{Literal, TokenStream, TokenTree};

/// Languages besides Spanish, in the order of `audioflow_i18n::Lang`.
const CATALOGS: [&str; 1] = [include_str!("../../../i18n/en.json")];

fn catalogs() -> &'static Vec<HashMap<String, String>> {
    static C: OnceLock<Vec<HashMap<String, String>>> = OnceLock::new();
    C.get_or_init(|| {
        CATALOGS
            .iter()
            .map(|c| serde_json::from_str(c).expect("i18n/*.json must map text to text"))
            .collect()
    })
}

/// The value of a string literal token.
fn value(t: &TokenTree) -> Option<String> {
    let src = match t {
        TokenTree::Literal(l) => l.to_string(),
        // A literal passed through another macro comes wrapped.
        TokenTree::Group(g) => {
            let mut inner = g.stream().into_iter();
            let (Some(only), None) = (inner.next(), inner.next()) else {
                return None;
            };
            return value(&only);
        }
        _ => return None,
    };
    if let Some(raw) = src.strip_prefix('r') {
        let raw = raw.trim_matches('#');
        return raw.strip_prefix('"')?.strip_suffix('"').map(str::to_owned);
    }
    unescape(src.strip_prefix('"')?.strip_suffix('"')?)
}

fn unescape(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut c = s.chars().peekable();
    while let Some(ch) = c.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match c.next()? {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '0' => out.push('\0'),
            '\n' => while c.next_if(|x| x.is_whitespace()).is_some() {},
            'u' => {
                let hex: String = c.by_ref().skip(1).take_while(|x| *x != '}').collect();
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            other => out.push(other),
        }
    }
    Some(out)
}

fn error(text: &str) -> TokenStream {
    format!("::std::compile_error!({text:?})")
        .parse()
        .unwrap_or_default()
}

/// Replaces the text (first token) by its translation, keeping its position in
/// the source so `format!` can see the variables around it.
fn version(input: &TokenStream, es: &str, catalog: usize) -> TokenStream {
    let text = catalogs()[catalog].get(es).map_or(es, String::as_str);
    let mut tokens = input.clone().into_iter();
    let span = tokens.next().map(|t| t.span());
    let mut l = Literal::string(text);
    if let Some(s) = span {
        l.set_span(s);
    }
    let mut out = TokenStream::from(TokenTree::Literal(l));
    out.extend(tokens);
    out
}

/// `match lang() { 1 => wrap(en), _ => wrap(es) }`
fn choose(input: TokenStream, wrap: &str) -> TokenStream {
    let Some(es) = input.clone().into_iter().next().as_ref().and_then(value) else {
        return error("the text must be a string literal");
    };
    let call = |args: TokenStream| -> TokenStream {
        use proc_macro::{Delimiter, Group};
        let mut out: TokenStream = wrap.parse().unwrap_or_default();
        out.extend([TokenTree::Group(Group::new(Delimiter::Parenthesis, args))]);
        out
    };
    let mut arms = TokenStream::new();
    for i in 0..CATALOGS.len() {
        arms.extend::<TokenStream>(format!("{} =>", i + 1).parse().unwrap_or_default());
        arms.extend(call(version(&input, &es, i)));
        arms.extend::<TokenStream>(",".parse().unwrap_or_default());
    }
    arms.extend::<TokenStream>("_ =>".parse().unwrap_or_default());
    arms.extend(call(input));
    let mut out: TokenStream = "match ::audioflow_i18n::index()"
        .parse()
        .unwrap_or_default();
    out.extend([TokenTree::Group(proc_macro::Group::new(
        proc_macro::Delimiter::Brace,
        arms,
    ))]);
    // In its own block, so it can be used anywhere an expression can.
    TokenStream::from(TokenTree::Group(proc_macro::Group::new(
        proc_macro::Delimiter::Brace,
        out,
    )))
}

/// A fixed text in the current language: `&'static str`.
#[proc_macro]
pub fn tr(input: TokenStream) -> TokenStream {
    choose(input, "")
}

/// `format!` in the current language. Values may change places by name or
/// number (`{0}`), and each version must use all of them.
#[proc_macro]
pub fn trf(input: TokenStream) -> TokenStream {
    choose(input, "::std::format!")
}

/// Every text and its translations, for tables that cannot call `tr!`.
#[proc_macro]
pub fn catalog(input: TokenStream) -> TokenStream {
    let i: usize = input.to_string().trim().parse().unwrap_or(0);
    let mut all: Vec<_> = catalogs()[i].iter().collect();
    all.sort();
    let list: String = all
        .iter()
        .map(|(es, other)| format!("({es:?}, {other:?}),"))
        .collect();
    format!("&[{list}]").parse().unwrap_or_default()
}
