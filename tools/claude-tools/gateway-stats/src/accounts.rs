//! The labels of the gateway's accounts.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;
use usage_format::{Account, Invalid};

use crate::files::if_exists;

const HETZNER: &str = "hetzner";
const API_KEY: &str = "claude:apikey:";

#[derive(Deserialize)]
struct Entry {
    stem: String,
    email: String,
    organization: String,
}

impl Entry {
    fn email_label(&self) -> Option<Account> {
        (!self.email.is_empty()).then(|| Account::fit(&self.email))
    }

    fn full_label(&self) -> Option<Account> {
        (!self.email.is_empty() && !self.organization.is_empty())
            .then(|| Account::fit(&format!("{} ({})", self.email, self.organization)))
    }
}

/// The label of each account by its stem, the name of its file without `.json`.
#[derive(Default)]
pub struct Labels(HashMap<String, Account>);

impl Labels {
    /// Reads the list of the gateway's accounts. Without the file there are no labels.
    pub fn read(path: &Path) -> Result<Self> {
        let Some(json) = if_exists(fs::read(path))? else {
            return Ok(Self::default());
        };
        let entries: Vec<Entry> = serde_json::from_slice(&json).map_err(Invalid::from)?;

        Ok(Self::new(&entries))
    }

    fn new(entries: &[Entry]) -> Self {
        // Compared as they are shown, since different names can become equal there.
        let unique = |entry: &Entry, label: fn(&Entry) -> Option<Account>| {
            label(entry).filter(|own| {
                let same = entries.iter().filter(|e| label(e).as_ref() == Some(own));

                same.count() == 1
            })
        };
        let labels = entries.iter().filter_map(|entry| {
            let label =
                unique(entry, Entry::email_label).or_else(|| unique(entry, Entry::full_label))?;

            Some((entry.stem.clone(), label))
        });

        Self(labels.collect())
    }

    /// The label of the account with this stem, or the stem itself without one.
    pub fn of_stem(&self, stem: &str) -> Account {
        self.0
            .get(stem)
            .cloned()
            .unwrap_or_else(|| Account::fit(stem))
    }

    /// The label of the account that a record names: by its file, or by a hash for the one that
    /// has an API key.
    pub fn of_record(&self, auth: &str) -> Account {
        if auth.starts_with(API_KEY) {
            return Account::fit(HETZNER);
        }

        self.of_stem(auth.strip_suffix(".json").unwrap_or(auth))
    }
}
