//! Patterns derived from npm/node-semver v7.8.6 internal/re.js (ISC).
//! Copyright (c) Isaac Z. Schlueter and Contributors.
//! Permission to use, copy, modify, and/or distribute this software for any
//! purpose with or without fee is hereby granted, provided that the above
//! copyright notice and this permission notice appear in all copies.
//!
//! THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
//! WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
//! MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
//! ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
//! WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
//! ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR
//! IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
//!
//! JS whitespace is normalized to ASCII space and JS digits are ASCII here.
//! The numeric bounds above 256 are redundant under our 256-byte input limit.

pub(super) const COMPARATORTRIM: &str = r#"([ ]{0,1})((?:<|>)?=?)[ ]{0,1}([v=[ ]]*([0-9]+)\.([0-9]+)\.([0-9]+)(?:-?((?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|[0-9]+)(?:\.(?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|[0-9]+))*))?(?:\+([a-zA-Z0-9-]{1,250}(?:\.[a-zA-Z0-9-]{1,250})*))?|[v=[ ]]*(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:(?:-((?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*)(?:\.(?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*))*)))?(?:\+([a-zA-Z0-9-]{1,250}(?:\.[a-zA-Z0-9-]{1,250})*))?)?)?)"#;
pub(super) const TILDETRIM: &str = r#"([ ]{0,1})(?:~>?)[ ]{1,1}"#;
pub(super) const CARETTRIM: &str = r#"([ ]{0,1})(?:\^)[ ]{1,1}"#;
pub(super) const TILDE: &str = r#"^(?:~>?)[v=[ ]]*(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:(?:-((?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*)(?:\.(?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*))*)))?(?:\+([a-zA-Z0-9-]{1,250}(?:\.[a-zA-Z0-9-]{1,250})*))?)?)?$"#;
pub(super) const CARET: &str = r#"^(?:\^)[v=[ ]]*(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:(?:-((?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*)(?:\.(?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*))*)))?(?:\+([a-zA-Z0-9-]{1,250}(?:\.[a-zA-Z0-9-]{1,250})*))?)?)?$"#;
pub(super) const XRANGE: &str = r#"^((?:<|>)?=?)[ ]{0,1}[v=[ ]]*(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:(?:-((?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*)(?:\.(?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*))*)))?(?:\+([a-zA-Z0-9-]{1,250}(?:\.[a-zA-Z0-9-]{1,250})*))?)?)?$"#;
pub(super) const HYPHENRANGE: &str = r#"^[ ]{0,1}([v=[ ]]*(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:(?:-((?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*)(?:\.(?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*))*)))?(?:\+([a-zA-Z0-9-]{1,250}(?:\.[a-zA-Z0-9-]{1,250})*))?)?)?)[ ]{1,1}-[ ]{1,1}([v=[ ]]*(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:\.(0|[1-9][0-9]*|x|X|\*)(?:(?:-((?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*)(?:\.(?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*))*)))?(?:\+([a-zA-Z0-9-]{1,250}(?:\.[a-zA-Z0-9-]{1,250})*))?)?)?)[ ]{0,1}$"#;
pub(super) const COMPARATOR: &str = r#"^((?:<|>)?=?)[ ]{0,1}(v?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-((?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*)(?:\.(?:[0-9]*[a-zA-Z-][a-zA-Z0-9-]{0,250}|0|[1-9][0-9]*))*))?(?:\+([a-zA-Z0-9-]{1,250}(?:\.[a-zA-Z0-9-]{1,250})*))?)$|^$"#;
