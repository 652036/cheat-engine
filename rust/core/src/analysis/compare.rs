//! Difference runs and cursor navigation over two snapshots of one address space.

use crate::{Error, Result, Snapshot};
use serde::Serialize;

const MAX_RUNS: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DifferenceRun {
    pub address: u64,
    pub length: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Differences {
    pub bytes_changed: usize,
    pub total_runs: usize,
    pub runs: Vec<DifferenceRun>,
}

/// Count every changed byte while retaining only a bounded number of runs.
pub fn differences(before: &Snapshot, after: &Snapshot, limit: usize) -> Result<Differences> {
    if !before.same_layout(after) {
        return Err(Error::Invalid("比较的快照必须有相同基址和长度".into()));
    }
    if limit > MAX_RUNS {
        return Err(Error::Invalid(format!("最多保留 {MAX_RUNS} 个差异区间")));
    }
    let mut differences = Differences {
        bytes_changed: 0,
        total_runs: 0,
        runs: Vec::new(),
    };
    let mut previous_changed = false;
    for (offset, (left, right)) in before.bytes().iter().zip(after.bytes()).enumerate() {
        let changed = left != right;
        if changed {
            differences.bytes_changed += 1;
            if !previous_changed {
                differences.total_runs += 1;
                if differences.runs.len() < limit {
                    differences.runs.push(DifferenceRun {
                        address: before.base() + offset as u64,
                        length: 1,
                    });
                }
            } else if differences.total_runs <= limit
                && let Some(run) = differences.runs.last_mut()
            {
                run.length += 1;
            }
        }
        previous_changed = changed;
    }
    Ok(differences)
}

/// A matching span. Address is the lower bound even for a backwards search.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ByteMatch {
    pub address: u64,
    pub length: usize,
    pub wrapped: bool,
}

/// Specify an inclusive cursor. Set skip_current when advancing past a previous match.
#[derive(Clone, Copy, Debug, Default)]
pub struct FindOptions {
    pub start: Option<u64>,
    pub backwards: bool,
    pub wrap: bool,
    pub skip_current: bool,
}

impl FindOptions {
    fn find(
        self,
        image: &Snapshot,
        width: usize,
        pending: &crate::Progress,
        test: impl Fn(usize) -> bool,
    ) -> Result<Option<ByteMatch>> {
        if pending.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let position = self
            .start
            .map(|position| image.offset(position))
            .transpose()?;
        if width == 0 || width > image.len() {
            return Ok(None);
        }
        let count = image.len() - width + 1;
        let cursor = position.unwrap_or(if self.backwards { count - 1 } else { 0 });
        let boundary = if self.backwards {
            (cursor + usize::from(!self.skip_current)).min(count)
        } else {
            (cursor + usize::from(self.skip_current)).min(count)
        };
        let passes = if self.backwards {
            [0..boundary, boundary..count]
        } else {
            [boundary..count, 0..boundary]
        };
        for (pass, range) in passes.into_iter().enumerate() {
            if pass == 1 && !self.wrap {
                break;
            }
            for index in 0..range.len() {
                let offset = if self.backwards {
                    range.end - index - 1
                } else {
                    range.start + index
                };
                if pending.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                if self.skip_current && offset == cursor {
                    continue;
                }
                if test(offset) {
                    return Ok(Some(ByteMatch {
                        address: image.base() + offset as u64,
                        length: width,
                        wrapped: pass == 1,
                    }));
                }
            }
        }
        Ok(None)
    }
}

/// Find the first complete pattern at or after the cursor (or before, in reverse).
/// Matches are allowed to overlap, but never wrap around the physical end of the image.
pub fn find_pattern(
    image: &Snapshot,
    pattern: &crate::Pattern,
    options: FindOptions,
    pending: &crate::Progress,
) -> Result<Option<ByteMatch>> {
    options.find(image, pattern.ty().width(), pending, |offset| {
        pattern.matches(&image.bytes()[offset..])
    })
}

/// Find the entire contiguous difference run containing the next changed byte.
pub fn find_difference(
    image: &Snapshot,
    reference: &Snapshot,
    options: FindOptions,
    pending: &crate::Progress,
) -> Result<Option<ByteMatch>> {
    if !image.same_layout(reference) {
        return Err(Error::Invalid("比较的快照必须有相同基址和长度".into()));
    }
    let differs = |offset: usize| image.bytes()[offset] != reference.bytes()[offset];
    let run_at = |offset: usize| -> Result<std::ops::Range<usize>> {
        let mut start = offset;
        let mut end = start + 1;
        while start > 0 && differs(start - 1) {
            if pending.is_cancelled() {
                return Err(Error::Cancelled);
            }
            start -= 1;
        }
        while end < image.len() && differs(end) {
            if pending.is_cancelled() {
                return Err(Error::Cancelled);
            }
            end += 1;
        }
        Ok(start..end)
    };
    // Skipping a run skips it in both passes, even if the cursor is in its middle.
    let ignored = if options.skip_current {
        let default = if options.backwards {
            image.last()
        } else {
            image.base()
        };
        let offset = image.offset(options.start.unwrap_or(default))?;
        if differs(offset) {
            run_at(offset)?
        } else {
            0..0
        }
    } else {
        0..0
    };
    let Some(found) = options.find(image, 1, pending, |offset| {
        !ignored.contains(&offset) && differs(offset)
    })?
    else {
        return Ok(None);
    };
    let run = run_at(image.offset(found.address)?)?;
    Ok(Some(ByteMatch {
        address: image.base() + run.start as u64,
        length: run.len(),
        wrapped: found.wrapped,
    }))
}
