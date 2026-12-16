//! Splits source text into tokens for the parser.

/// A word in the source text.
#[derive(Debug, PartialEq)]
pub struct Token {
    /// The characters of the word.
    pub text: String,
}

/// Splits `text` at whitespace.
pub fn tokenize(text: &str) -> Vec<Token> {
    text.split_whitespace()
        .map(|word| Token {
            text: word.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! How `tokenize` turns source text into tokens.

    const SAMPLE_TEXT: &str = "a bc";

    /// Plain input without surprises.
    mod basics {
        use super::SAMPLE_TEXT;
        use crate::tokens;

        /// Words become tokens.
        ///
        /// Whitespace separates tokens and does not appear in the output.
        #[test]
        fn words() {
            let texts: Vec<String> = tokens::tokenize(SAMPLE_TEXT)
                .into_iter()
                .map(|token| token.text)
                .collect();
            assert_eq!(texts, ["a", "bc"]);
        }
    }

    /// Inputs that tend to break tokenizers.
    mod edge_cases {
        use crate::tokens;

        /// Empty input returns no tokens.
        #[test]
        fn empty() {
            assert_eq!(tokens::tokenize(""), []);
        }

        #[test]
        fn token() {
            let token = tokens::Token {
                text: "a".to_string(),
            };
            assert_eq!(token.text, "a");
        }
    }
}
