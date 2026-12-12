use super::*;
use serde::de::DeserializeOwned;
use std::{collections::HashMap, io::Seek};

// Small, length-delimited metadata records have a closed schema. Lists in
// the outer stream are count-bounded before allocating any backing storage.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageMeta {
    name: String,
    draft: WorkspaceDraft,
    cursor: usize,
    references: usize,
    rounds: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoundMeta {
    roles: [u16; 3],
    round: usize,
    mode: Option<Mode>,
    duration: Option<Duration>,
    show_hex: bool,
    version: u16,
    group: Option<(String, bool)>,
}

#[derive(Default)]
struct Budget {
    metadata: usize,
    storage: usize,
}
impl Budget {
    fn add(&mut self, bytes: usize) -> Result<()> {
        self.storage = self.storage.saturating_add(bytes);
        if self.storage > MAX_WORKSPACE_BYTES {
            return Err(invalid("工作区的快照、候选和元数据合计不可超过 1 GiB"));
        }
        Ok(())
    }
    fn meta(&mut self, len: usize, limit: usize) -> Result<()> {
        self.metadata = self.metadata.saturating_add(len);
        if len > limit || self.metadata > MAX_METADATA {
            return Err(invalid("工作区的扫描条件或元数据过大"));
        }
        self.add(len)
    }
    fn write(&mut self, out: &mut impl Write, value: &impl Serialize, limit: usize) -> Result<()> {
        let bytes = serde_json::to_vec(value).map_err(|_| invalid("无法序列化扫描条件"))?;
        self.meta(bytes.len(), limit)?;
        out.write_all(&(bytes.len() as u32).to_le_bytes())?;
        out.write_all(&bytes)?;
        Ok(())
    }
    fn read<T: DeserializeOwned>(&mut self, input: &mut impl Read, limit: usize) -> Result<T> {
        let len = u32::from_le_bytes(read(input)?) as usize;
        self.meta(len, limit)?;
        let mut bytes = vec![0; len];
        input.read_exact(&mut bytes)?;
        serde_json::from_slice(&bytes).map_err(|_| invalid("工作区元数据损坏或包含不支持的字段"))
    }
}

#[derive(Default)]
struct Images<'a> {
    items: Vec<&'a Snapshot>,
    positions: HashMap<*const u8, u16>,
}
impl<'a> Images<'a> {
    fn collect(workspace: &'a ScanWorkspace, budget: &mut Budget) -> Result<Self> {
        let mut pool = Self::default();
        let mut add = |image: &'a Snapshot| {
            pool.positions
                .entry(image.bytes().as_ptr())
                .or_insert_with(|| {
                    let id = pool.items.len() as u16;
                    pool.items.push(image);
                    id
                });
        };
        add(&workspace.image);
        for page in &workspace.pages {
            page.validate(&workspace.image)?;
            for record in &page.history {
                let search = &record.results;
                add(search.image());
                add(search.first_image());
                add(search.previous_image());
                budget.add(search.candidate_bytes())?;
            }
            for reference in &page.references {
                add(&reference.image);
            }
        }
        budget.add(pool.items.len().saturating_mul(workspace.image.len()))?;
        Ok(pool)
    }
    fn index(&self, image: &Snapshot) -> u16 {
        self.positions[&image.bytes().as_ptr()]
    }
}

fn validate_count(pages: usize, active: usize) -> Result<()> {
    if pages == 0 || pages > MAX_WORKSPACE_PAGES || active >= pages {
        return Err(invalid("工作区页数或活动页索引无效"));
    }
    Ok(())
}

const CHUNK: usize = 128 * 1024;
const ROUND_JSON: usize = crate::value::MAX_VALUE_TEXT_LEN + 1024;

pub(super) fn validate(workspace: &ScanWorkspace) -> Result<()> {
    validate_count(workspace.pages.len(), workspace.active)?;
    Images::collect(workspace, &mut Budget::default())?;
    Ok(())
}

pub(super) fn save(
    workspace: &ScanWorkspace,
    path: &Path,
    overwrite: bool,
    progress: &Progress,
) -> Result<()> {
    progress.check()?;
    validate_count(workspace.pages.len(), workspace.active)?;
    let mut budget = Budget::default();
    let images = Images::collect(workspace, &mut budget)?;
    progress.begin(images.items.len() * workspace.image.len() + workspace.pages.len())?;
    progress.save_file(path, overwrite, |file| {
        let mut out = Checked {
            inner: BufWriter::new(file),
            hash: Hasher::new(),
        };
        out.write_all(MAGIC)?;
        out.write_all(&VERSION.to_le_bytes())?;
        out.write_all(&[workspace.pages.len() as u8, workspace.active as u8])?;
        out.write_all(&workspace.image.base().to_le_bytes())?;
        out.write_all(&(workspace.image.len() as u32).to_le_bytes())?;
        out.write_all(&(images.items.len() as u16).to_le_bytes())?;
        for image in &images.items {
            for bytes in image.bytes().chunks(CHUNK) {
                progress.check()?;
                out.write_all(bytes)?;
                progress.advance(bytes.len());
            }
        }
        for page in &workspace.pages {
            progress.check()?;
            let header = PageMeta {
                name: page.name.clone(),
                draft: page.draft.clone(),
                cursor: page.cursor,
                references: page.references.len(),
                rounds: page.history.len(),
            };
            budget.write(&mut out, &header, MAX_PAGE_JSON)?;
            for item in &page.references {
                budget.write(&mut out, &(&item.name, images.index(&item.image)), 1024)?;
            }
            for record in &page.history {
                progress.check()?;
                let search = &record.results;
                let group = search.lanes()[0]
                    .group
                    .as_ref()
                    .and_then(crate::Pattern::group_source)
                    .map(|(s, c)| (s.to_owned(), c));
                let version = match search.family() {
                    SearchFamily::Single(_) if group.is_some() => GROUP,
                    SearchFamily::Single(_) => SINGLE,
                    SearchFamily::Numeric => MIXED,
                    SearchFamily::BitOffsets => BIT_OFFSETS,
                    SearchFamily::TextEncodings => TEXT_ENCODINGS,
                };
                let header = RoundMeta {
                    roles: [
                        search.image(),
                        search.first_image(),
                        search.previous_image(),
                    ]
                    .map(|s| images.index(s)),
                    round: search.round(),
                    mode: record.mode,
                    duration: record.duration,
                    show_hex: record.show_hex,
                    version,
                    group,
                };
                budget.write(&mut out, &header, ROUND_JSON)?;
                for lane in search.lanes() {
                    write_type(&mut out, lane.ty)?;
                    Lane::from_scan(lane).write(&mut out)?;
                }
                for lane in search.lanes() {
                    progress.check()?;
                    lane.candidates.write_storage(&mut out)?;
                }
            }
            progress.advance(1);
        }
        out.inner.write_all(&out.hash.finalize().to_le_bytes())?;
        out.inner.flush()?;
        if out.inner.stream_position()? > MAX_WORKSPACE_BYTES as u64 {
            return Err(invalid("工作区文件不可超过 1 GiB"));
        }
        progress.check()
    })
}

pub(super) fn load(path: &Path, progress: &Progress) -> Result<ScanWorkspace> {
    progress.check()?;
    let mut file = open_regular(path)?;
    let file_len = file.metadata()?.len();
    if !(31..=MAX_WORKSPACE_BYTES as u64).contains(&file_len) {
        return Err(invalid("工作区文件为空、截断或超过 1 GiB"));
    }
    progress.begin(file_len as usize * 2)?;
    // Verify before trusting sizes. Recheck the same handle while parsing so
    // replacement or mutation between the two passes cannot be accepted.
    let mut crc = Hasher::new();
    let mut remaining = file_len as usize - CHECKSUM_LEN;
    let mut chunk = vec![0u8; CHUNK];
    while remaining > 0 {
        progress.check()?;
        let len = remaining.min(CHUNK);
        file.read_exact(&mut chunk[..len])?;
        crc.update(&chunk[..len]);
        remaining -= len;
        progress.advance(len);
    }
    let checksum = u32::from_le_bytes(read(&mut file)?);
    if crc.finalize() != checksum {
        return Err(invalid("工作区完整性校验失败"));
    }
    file.rewind()?;
    let mut input = Checked {
        inner: BufReader::new(file),
        hash: Hasher::new(),
    };
    if &read::<8>(&mut input)? != MAGIC || u16::from_le_bytes(read(&mut input)?) != VERSION {
        return Err(invalid("工作区文件标识或版本不受支持"));
    }
    let [count, active] = read(&mut input)?.map(usize::from);
    validate_count(count, active)?;
    let base = u64::from_le_bytes(read(&mut input)?);
    let width = u32::from_le_bytes(read(&mut input)?) as usize;
    let total = u16::from_le_bytes(read(&mut input)?) as usize;
    if !(1..=MAX_IMAGES).contains(&total)
        || !(1..=MAX_SNAPSHOT_LEN).contains(&width)
        || base.checked_add(width as u64 - 1).is_none()
        || total.saturating_mul(width) > file_len as usize - 30
    {
        return Err(invalid("工作区的共享快照布局无效"));
    }
    let mut budget = Budget::default();
    budget.add(total * width)?;
    let mut images = Vec::with_capacity(total);
    for _ in 0..total {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(width)
            .map_err(|_| invalid("快照内存不足"))?;
        bytes.resize(width, 0);
        for block in bytes.chunks_mut(CHUNK) {
            progress.check()?;
            input.read_exact(block)?;
            progress.advance(block.len());
        }
        images.push(Snapshot::new(base, bytes)?);
    }
    let mut used = vec![false; images.len()];
    used[0] = true;
    let mut pages = Vec::with_capacity(count);
    for _ in 0..count {
        let header: PageMeta = budget.read(&mut input, MAX_PAGE_JSON)?;
        if header.references > MAX_WORKSPACE_REFERENCES || header.rounds > MAX_WORKSPACE_ROUNDS {
            return Err(invalid("工作区的参照或轮次过多"));
        }
        let mut references = Vec::with_capacity(header.references);
        for _ in 0..header.references {
            let (name, index): (String, u16) = budget.read(&mut input, 1024)?;
            let image = images
                .get(index as usize)
                .ok_or_else(|| invalid("参照映像编号无效"))?
                .clone();
            used[index as usize] = true;
            references.push(NamedSnapshot { name, image });
        }
        let mut history = Vec::with_capacity(header.rounds);
        for _ in 0..header.rounds {
            progress.check()?;
            history.push(load_round(
                &mut input,
                &mut budget,
                &images,
                &mut used,
                progress,
            )?);
        }
        let page = WorkspacePage {
            name: header.name,
            draft: header.draft,
            cursor: header.cursor,
            references,
            history,
        };
        page.validate(&images[0])?;
        pages.push(page);
    }
    if input.hash.finalize() != checksum
        || u32::from_le_bytes(read(&mut input.inner)?) != checksum
        || input.inner.read(&mut [0])? != 0
        || used.contains(&false)
    {
        return Err(invalid("工作区校验失败或含未引用的数据"));
    }
    progress.finish()?;
    Ok(ScanWorkspace {
        image: images[0].clone(),
        pages,
        active,
    })
}

fn load_round(
    input: &mut impl Read,
    budget: &mut Budget,
    images: &[Snapshot],
    used: &mut [bool],
    progress: &Progress,
) -> Result<WorkspaceRound> {
    let meta: RoundMeta = budget.read(input, ROUND_JSON)?;
    let count = match meta.version {
        SINGLE | GROUP => 1,
        MIXED => 6,
        BIT_OFFSETS => 8,
        TEXT_ENCODINGS => 2,
        _ => return Err(invalid("工作区扫描类型版本无效")),
    };
    let roles = meta.roles.map(usize::from);
    if meta.round == 0
        || roles.iter().any(|&i| i >= images.len())
        || (meta.round == 1 && roles != [roles[0]; 3])
        || meta.group.is_some() != (meta.version == GROUP)
    {
        return Err(invalid("工作区扫描轮次或快照引用无效"));
    }
    for index in roles {
        used[index] = true;
    }
    let lanes = (0..count)
        .map(|_| {
            let ty = read_type(input)?;
            Lane::read(input, ty)
        })
        .collect::<Result<Vec<_>>>()?;
    let shared = Shared {
        base: images[0].base(),
        bytes_len: images[0].len(),
        count: images.len(),
        roles,
        round: meta.round,
    };
    validate_lanes(&shared, &lanes, meta.version)?;
    let group = if let Some((text, case_sensitive)) = meta.group {
        let pattern = crate::Pattern::parse(Kind::Group, &text, case_sensitive)?;
        if pattern.ty() != lanes[0].ty {
            return Err(invalid("工作区分组条件与值类型不一致"));
        }
        Some(pattern)
    } else {
        None
    };
    let mut scans = Vec::with_capacity(count);
    for lane in lanes {
        progress.check()?;
        if lane.tile_bytes > MAX_WORKSPACE_BYTES.saturating_sub(budget.storage) {
            return Err(invalid("工作区候选存储过大"));
        }
        let candidates = Arc::new(lane.read_candidates(input)?);
        budget.add(candidates.allocated_bytes())?;
        scans.push(Scan {
            group: group.clone(),
            grid: lane.grid,
            candidates,
            ty: lane.ty,
            image: images[roles[0]].clone(),
            first: images[roles[1]].clone(),
            previous: images[roles[2]].clone(),
            round: meta.round,
        });
    }
    let results = if count == 1 {
        Search::Single(scans.remove(0))
    } else {
        Search::from_parallel(scans)
    };
    Ok(WorkspaceRound {
        results,
        mode: meta.mode,
        duration: meta.duration,
        show_hex: meta.show_hex,
    })
}
