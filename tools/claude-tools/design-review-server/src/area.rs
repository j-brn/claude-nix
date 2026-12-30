//! The area of an artifact that a comment points at, and the limits on it.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::files;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Theme {
    Light,
    Dark,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Area {
    revision: u64,
    rect: [u32; 4],
    size: [u32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    theme: Option<Theme>,
    #[serde(skip_serializing_if = "Option::is_none")]
    navigated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reported_by_mockup: Option<Reported>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reported {
    scroll: [u32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    elements: Vec<Element>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Element {
    selector: String,
    text: String,
}

pub(crate) fn check_area(
    area: &Area,
    mockup: bool,
    current: u64,
    on_file: usize,
    total: usize,
) -> Result<()> {
    let [x, y, w, h] = area.rect;
    let [width, height] = area.size;
    // Subtracts after the bound check, so no rectangle can overflow.
    let fits = |at: u32, len: u32, size: u32| len >= 1 && len <= size && at <= size - len;

    ensure!(on_file <= 20, "more than 20 areas on one file");
    ensure!(total <= 200, "more than 200 areas in the verdict");
    ensure!(
        (1..=current).contains(&area.revision),
        "revision {} is not one of 1 to {current}",
        area.revision
    );
    ensure!(
        (1..=1_000_000).contains(&width) && (1..=1_000_000).contains(&height),
        "size is not within 1 to 1000000"
    );
    ensure!(
        fits(x, w, width) && fits(y, h, height),
        "rect does not lie inside size"
    );
    ensure!(
        area.theme.is_some() == mockup && area.navigated.is_some() == mockup,
        "theme and navigated are required on a mockup and absent otherwise"
    );

    let Some(reported) = &area.reported_by_mockup else {
        return Ok(());
    };

    ensure!(mockup, "reported_by_mockup is only for a mockup");
    ensure!(
        reported.scroll.iter().all(|&s| s <= 10_000_000),
        "scroll is above 10000000"
    );
    ensure!(
        reported
            .path
            .as_deref()
            .is_none_or(|p| p.len() <= 200 && p.ends_with(".html") && files::plain(p)),
        "path is not a plain path of an .html file of at most 200 bytes"
    );
    ensure!(reported.elements.len() <= 4, "more than 4 elements");
    ensure!(
        reported
            .elements
            .iter()
            .all(|e| shown(&e.selector, 100) && shown(&e.text, 80)),
        "a selector longer than 100 or a text longer than 80 characters, or an invisible character"
    );

    Ok(())
}

fn shown(s: &str, max: usize) -> bool {
    s.chars().count() <= max
        && !s.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
                    | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FE00}'..='\u{FE0F}'
                    | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}'
                    | '\u{E0100}'..='\u{E01EF}')
        })
}
