//! Versioned, offline workspace. Only scan state and image bytes are represented
//! here; there are deliberately no filesystem paths, live actions or callbacks.
use super::*;
use crate::{Alignment, Mode, Progress, Query, RangeSpec, SearchOptions, parse_address};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, time::Duration};

mod codec;

pub const MAX_WORKSPACE_BYTES: usize = 1024 * 1024 * 1024;
pub const MAX_WORKSPACE_PAGES: usize = 12;
pub const MAX_WORKSPACE_ROUNDS: usize = 16;
pub const MAX_WORKSPACE_REFERENCES: usize = 16;
const MAX_IMAGES: usize =
    1 + MAX_WORKSPACE_PAGES * (MAX_WORKSPACE_ROUNDS * 3 + MAX_WORKSPACE_REFERENCES);
const MAX_METADATA: usize = 16 * 1024 * 1024;
const MAX_PAGE_JSON: usize = 1024 * 1024;
const MAGIC: &[u8; 8] = b"CEWORK\x1a\n";
const VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkspaceReference {
    #[default]
    Last,
    First,
    Compared,
    Saved(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkspaceAlignment {
    #[default]
    Any,
    Multiple,
    Suffix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceColumns {
    pub ty: bool,
    pub current: bool,
    pub last: bool,
    pub previous: bool,
    pub first: bool,
    pub reference: bool,
}

impl Default for WorkspaceColumns {
    fn default() -> Self {
        Self {
            ty: false,
            current: true,
            last: false,
            previous: true,
            first: true,
            reference: false,
        }
    }
}

/// Keep text inputs as typed, including incomplete numeric ranges. They are
/// not executed during load and must pass normal query validation on use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceDraft {
    pub query: Query,
    pub options: SearchOptions,
    pub reference: WorkspaceReference,
    pub start: String,
    pub end: String,
    pub alignment: WorkspaceAlignment,
    pub multiple: String,
    pub suffix: String,
    pub show_hex: bool,
    pub columns: WorkspaceColumns,
    pub interval_ms: u64,
}

impl Default for WorkspaceDraft {
    fn default() -> Self {
        Self {
            query: Query::default(),
            options: SearchOptions::default(),
            reference: WorkspaceReference::Last,
            start: String::new(),
            end: String::new(),
            alignment: WorkspaceAlignment::Any,
            multiple: "4".into(),
            suffix: String::new(),
            show_hex: false,
            columns: WorkspaceColumns::default(),
            interval_ms: 1000,
        }
    }
}

impl WorkspaceDraft {
    /// Parse the same absolute-address input syntax on the desktop and CLI.
    pub fn range(&self) -> Result<RangeSpec> {
        let address = |text: &str| -> Result<Option<u64>> {
            if text.trim().is_empty() {
                return Ok(None);
            }
            parse_address(text).map(Some)
        };
        let alignment = match self.alignment {
            WorkspaceAlignment::Any => Alignment::Any,
            WorkspaceAlignment::Multiple => Alignment::Multiple(
                self.multiple
                    .trim()
                    .parse()
                    .map_err(|_| invalid("对齐倍数需要十进制正整数。"))?,
            ),
            WorkspaceAlignment::Suffix => Alignment::Suffix(self.suffix.trim().to_owned()),
        };
        Ok(RangeSpec {
            start: address(&self.start)?,
            end: address(&self.end)?,
            alignment,
        })
    }

    /// Apply the user's explicit scan command. Loading a workspace never
    /// runs this function, so incomplete drafts are safe to keep and edit.
    pub fn run(
        &self,
        image: &Snapshot,
        previous: Option<&Search>,
        reference: Option<&Snapshot>,
        progress: &Progress,
    ) -> Result<Search> {
        match previous {
            Some(scan) => {
                scan.next_with_options(image, &self.query, reference, &self.options, progress)
            }
            None => Search::first_with_options(
                image,
                &self.query,
                &self.range()?,
                &self.options,
                progress,
            ),
        }
    }
}

#[derive(Clone, Debug)]
pub struct WorkspaceRound {
    pub results: Search,
    pub mode: Option<Mode>,
    pub duration: Option<Duration>,
    pub show_hex: bool,
}

#[derive(Clone, Debug)]
pub struct NamedSnapshot {
    pub name: String,
    pub image: Snapshot,
}

#[derive(Clone, Debug, Default)]
pub struct WorkspacePage {
    pub name: String,
    pub draft: WorkspaceDraft,
    pub history: Vec<WorkspaceRound>,
    pub cursor: usize,
    pub references: Vec<NamedSnapshot>,
}

impl WorkspacePage {
    pub fn result(&self) -> Option<&Search> {
        self.history.get(self.cursor).map(|r| &r.results)
    }
    /// Execute the current draft explicitly against the active snapshot.
    /// A selected comparison can be distinct from chronological history.
    pub fn run_draft(&self, current: &Snapshot, progress: &Progress) -> Result<Search> {
        self.validate(current)?;
        let result = self.result();
        let reference = match self.draft.reference {
            WorkspaceReference::Last => result.map(Search::image),
            WorkspaceReference::First => result.map(Search::first_image),
            WorkspaceReference::Compared => result.map(Search::previous_image),
            WorkspaceReference::Saved(index) => self.references.get(index).map(|item| &item.image),
        };
        self.draft.run(current, result, reference, progress)
    }
    pub fn validate(&self, current: &Snapshot) -> Result<()> {
        if !valid_name(&self.name)
            || self.references.len() > MAX_WORKSPACE_REFERENCES
            || self.history.len() > MAX_WORKSPACE_ROUNDS
            || self.cursor >= self.history.len().max(1)
            || self.draft.query.kind == Kind::UnboundCustom
            || self.draft.query.bit_start > 7
            || self.draft.query.value_len > crate::MAX_VALUE_WIDTH
            || !(250..=60000).contains(&self.draft.interval_ms)
            || matches!(self.draft.reference,WorkspaceReference::Saved(index) if index>=self.references.len())
        {
            return Err(invalid("工作区的扫描页、历史或参照索引无效"));
        }
        if self
            .draft
            .query
            .value
            .len()
            .saturating_add(self.draft.query.value2.len())
            > MAX_PAGE_JSON
            || [
                &self.draft.start,
                &self.draft.end,
                &self.draft.multiple,
                &self.draft.suffix,
            ]
            .iter()
            .any(|s| s.len() > 4096)
        {
            return Err(invalid("工作区中的扫描条件过长"));
        }
        let mut names = HashSet::new();
        for item in &self.references {
            if !valid_name(&item.name)
                || !names.insert(item.name.as_str())
                || !item.image.same_layout(current)
            {
                return Err(invalid("工作区的参照重名、格式无效或布局不一致"));
            }
        }
        let mut earlier: Option<&Search> = None;
        for record in &self.history {
            let result = &record.results;
            if [
                result.image(),
                result.first_image(),
                result.previous_image(),
            ]
            .iter()
            .any(|s| !s.same_layout(current))
                || earlier.is_some_and(|prior| {
                    prior.types().ne(result.types())
                        || !matches!(result.round().checked_sub(prior.round()), Some(0 | 1))
                })
            {
                return Err(invalid("工作区的历史类型、轮次或快照布局不一致"));
            }
            earlier = Some(result);
        }
        if let Some(result) = self.result() {
            let query = &self.draft.query;
            let options = self.draft.options;
            let kind = match result.family() {
                SearchFamily::Single(kind) => kind,
                SearchFamily::Numeric => Kind::U32,
                SearchFamily::BitOffsets => Kind::Bits,
                SearchFamily::TextEncodings => Kind::Utf8,
            };
            if query.kind != kind
                || query.all_numeric != result.is_all()
                || options.any_bit != (result.family() == SearchFamily::BitOffsets)
                || options.both_strings != (result.family() == SearchFamily::TextEncodings)
            {
                return Err(invalid("工作区当前条件与扫描类型不一致"));
            }
        }
        Ok(())
    }
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.trim() == name
        && name.chars().count() <= 48
        && !name.chars().any(char::is_control)
}

/// One current image is shared by every page. The on-disk image pool also
/// preserves sharing between all historical rounds and named references.
#[derive(Clone, Debug)]
pub struct ScanWorkspace {
    pub image: Snapshot,
    pub pages: Vec<WorkspacePage>,
    pub active: usize,
}

impl ScanWorkspace {
    /// Check page invariants and the cumulative in-memory image/index budget.
    /// Serialization also checks encoded metadata and the final file size.
    pub fn validate(&self) -> Result<()> {
        codec::validate(self)
    }

    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        self.save_with_progress(path, overwrite, &Progress::default())
    }

    pub fn save_with_progress(
        &self,
        path: &Path,
        overwrite: bool,
        progress: &Progress,
    ) -> Result<()> {
        codec::save(self, path, overwrite, progress)
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with_progress(path, &Progress::default())
    }

    pub fn load_with_progress(path: &Path, progress: &Progress) -> Result<Self> {
        codec::load(path, progress)
    }
}
