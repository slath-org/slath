// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Which secrets the expressions of a job name, so that it gets no others.

use std::collections::BTreeSet;

use crate::Named;
use crate::scopes::STEP;
use crate::template::Template;

/// The secrets that texts with `${{ }}` name.
#[derive(Debug, Clone)]
pub struct NamedSecrets(Named);

impl Default for NamedSecrets {
    fn default() -> Self {
        Self(Named::of("secrets"))
    }
}

impl NamedSecrets {
    /// Adds those of a text. One that isn't valid names none.
    pub fn read(&mut self, text: &str) {
        if let Ok(template) = Template::parse(text, STEP) {
            template.expressions().for_each(|expr| self.0.read(expr));
        }
    }

    /// Their names, as [`Named::names`] has them.
    #[must_use]
    pub fn names(&self) -> Option<&BTreeSet<String>> {
        self.0.names()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn named(texts: &[&str]) -> Option<Vec<String>> {
        let mut named = NamedSecrets::default();
        texts.iter().for_each(|text| named.read(text));
        Some(named.names()?.iter().cloned().collect())
    }

    #[test]
    fn conf_ci_03_a_job_names_its_secrets() {
        let texts = [
            "a ${{ secrets.ONE }} b ${{ format('{0}', secrets['two']) || secrets.One }}",
            "secrets.NOT_AN_EXPRESSION ${{ env.secrets }} ${{ 'secrets.TEXT' }}",
            "${{ secrets.BROKEN",
        ];
        assert_eq!(named(&texts).unwrap(), ["ONE", "TWO"]);
        assert_eq!(named(&[]).unwrap(), [""; 0]);
    }

    #[test]
    fn conf_ci_03_a_computed_name_can_be_any_secret() {
        for text in [
            "${{ secrets[matrix.key] }}",
            "${{ toJSON(secrets) }}",
            "${{ secrets.* }}",
            "${{ secrets.ONE }} ${{ secrets[secrets.TWO] }}",
        ] {
            assert_eq!(named(&[text]), None, "{text}");
        }
    }
}
