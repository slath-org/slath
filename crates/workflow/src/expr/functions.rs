// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The functions of expressions.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Function {
    Case,
    Contains,
    StartsWith,
    EndsWith,
    Format,
    Join,
    ToJson,
    FromJson,
    /// These depend on the job.
    HashFiles,
    Success,
    Failure,
    Always,
    Cancelled,
}

impl Function {
    pub const ALL: [Self; 13] = [
        Self::Case,
        Self::Contains,
        Self::StartsWith,
        Self::EndsWith,
        Self::Format,
        Self::Join,
        Self::ToJson,
        Self::FromJson,
        Self::HashFiles,
        Self::Success,
        Self::Failure,
        Self::Always,
        Self::Cancelled,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Case => "case",
            Self::Contains => "contains",
            Self::StartsWith => "startsWith",
            Self::EndsWith => "endsWith",
            Self::Format => "format",
            Self::Join => "join",
            Self::ToJson => "toJSON",
            Self::FromJson => "fromJSON",
            Self::HashFiles => "hashFiles",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Always => "always",
            Self::Cancelled => "cancelled",
        }
    }

    pub(super) fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|f| f.name().eq_ignore_ascii_case(name))
    }

    /// Whether it needs nothing but its arguments.
    pub fn works_everywhere(self) -> bool {
        !matches!(
            self,
            Self::HashFiles | Self::Success | Self::Failure | Self::Always | Self::Cancelled
        )
    }

    pub(super) fn check_count(self, count: usize) -> Result<(), &'static str> {
        let (min, max) = match self {
            Self::Case => (3, usize::MAX),
            Self::Contains | Self::StartsWith | Self::EndsWith => (2, 2),
            Self::Format | Self::HashFiles => (1, 255),
            Self::Join => (1, 2),
            Self::ToJson | Self::FromJson => (1, 1),
            Self::Success | Self::Failure | Self::Always | Self::Cancelled => (0, 0),
        };
        if count < min {
            return Err("Too few parameters supplied");
        }
        if count > max {
            return Err("Too many parameters supplied");
        }
        if self == Self::Case && count.is_multiple_of(2) {
            return Err("Even number of parameters supplied, requires an odd number of parameters");
        }
        Ok(())
    }
}
