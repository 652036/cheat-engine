//! Deterministic snapshots for the offline Rust tutorial.

use crate::{Address, Kind, LiveRange, Result, Snapshot, Table, TableEntry, ValueType};
use std::{fs, io, path::Path};

const LENGTH: usize = 0x4000;
const DECOY_HEALTH: [usize; 5] = [0x80, 0xB0, 0x218, 0x280, 0x350];

/// A fixed set of snapshots with deliberately placed typed data and pointer paths.
#[derive(Clone, Debug)]
pub struct Demo {
    initial: Snapshot,
    damaged: Snapshot,
    relocated: Snapshot,
}

impl Demo {
    pub const BASE: u64 = 0x1000_0000;
    pub const HEALTH: u64 = Self::BASE + 0x1A0;
    pub const HIDDEN: u64 = Self::BASE + 0x258;
    pub const FLOAT: u64 = Self::BASE + 0x2B0;
    pub const DOUBLE: u64 = Self::BASE + 0x2D8;
    pub const TEXT: u64 = Self::BASE + 0x310;
    pub const TEXT_LEN: usize = 16;
    pub const POINTER_ROOT: u64 = Self::BASE + 0x40;
    pub const POINTER_OFFSETS: [i64; 2] = [0x18, 0x28];
    pub const RELOCATED_HEALTH: u64 = Self::BASE + 0x980;
    pub const INITIAL_HEALTH: u32 = 100;
    pub const DAMAGED_HEALTH: u32 = 73;

    pub fn new() -> Result<Self> {
        let mut seed = 0x84BE_0298_u32;
        let mut initial: Vec<u8> = (0..LENGTH)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        for offset in DECOY_HEALTH {
            initial[offset..offset + 4].copy_from_slice(&Self::INITIAL_HEALTH.to_le_bytes());
        }
        for (address, value) in [(Self::BASE + 0x360, 37.5_f32), (Self::BASE + 0x364, 37.5)] {
            write(&mut initial, address, &value.to_le_bytes());
        }
        write(&mut initial, Self::BASE + 0x368, &62.125_f64.to_le_bytes());
        write_text(&mut initial, Self::BASE + 0x390, "练习开始");

        write(
            &mut initial,
            Self::HEALTH,
            &Self::INITIAL_HEALTH.to_le_bytes(),
        );
        write(&mut initial, Self::HIDDEN, &1_384_721_i32.to_le_bytes());
        write(&mut initial, Self::FLOAT, &37.5_f32.to_le_bytes());
        write(&mut initial, Self::DOUBLE, &62.125_f64.to_le_bytes());
        write_text(&mut initial, Self::TEXT, "练习开始");
        write_pointers(&mut initial, Self::BASE + 0x500, Self::HEALTH);
        write(
            &mut initial,
            Self::BASE + 0x60,
            &(Self::HEALTH - 0x28).to_le_bytes(),
        );

        let mut damaged = initial.clone();
        write(
            &mut damaged,
            Self::HEALTH,
            &Self::DAMAGED_HEALTH.to_le_bytes(),
        );
        write(
            &mut damaged,
            Self::BASE + DECOY_HEALTH[0] as u64,
            &99_u32.to_le_bytes(),
        );
        write(&mut damaged, Self::HIDDEN, &1_439_822_i32.to_le_bytes());
        write(&mut damaged, Self::FLOAT, &20.25_f32.to_le_bytes());
        write(&mut damaged, Self::DOUBLE, &44.5_f64.to_le_bytes());
        write_text(&mut damaged, Self::TEXT, "练习进行中");

        let mut relocated = damaged.clone();
        write(&mut relocated, Self::HEALTH, &0_u32.to_le_bytes());
        write(&mut relocated, Self::BASE + 0x518, &0_u64.to_le_bytes());
        write(
            &mut relocated,
            Self::RELOCATED_HEALTH,
            &Self::DAMAGED_HEALTH.to_le_bytes(),
        );
        write_pointers(&mut relocated, Self::BASE + 0xB00, Self::RELOCATED_HEALTH);

        Ok(Self {
            initial: Snapshot::new(Self::BASE, initial)?,
            damaged: Snapshot::new(Self::BASE, damaged)?,
            relocated: Snapshot::new(Self::BASE, relocated)?,
        })
    }

    pub fn initial(&self) -> &Snapshot {
        &self.initial
    }

    pub fn damaged(&self) -> &Snapshot {
        &self.damaged
    }

    pub fn relocated(&self) -> &Snapshot {
        &self.relocated
    }

    /// Patches submitted to the tutorial host may update these typed fields.
    pub fn writable_ranges() -> Vec<LiveRange> {
        vec![
            LiveRange {
                address: Self::HEALTH,
                len: 4,
            },
            LiveRange {
                address: Self::HIDDEN,
                len: 4,
            },
            LiveRange {
                address: Self::FLOAT,
                len: 4,
            },
            LiveRange {
                address: Self::DOUBLE,
                len: 8,
            },
            LiveRange {
                address: Self::TEXT,
                len: Self::TEXT_LEN,
            },
        ]
    }

    pub fn table(&self) -> Result<Table> {
        let fields = [
            ("生命值", Self::HEALTH, Kind::U32, 0),
            ("隐藏整数", Self::HIDDEN, Kind::I32, 0),
            ("单精度数值", Self::FLOAT, Kind::F32, 0),
            ("双精度数值", Self::DOUBLE, Kind::F64, 0),
            ("练习状态", Self::TEXT, Kind::Utf8, Self::TEXT_LEN),
            ("可重定位的生命值", Self::POINTER_ROOT, Kind::U32, 0),
        ];
        let entries = fields
            .into_iter()
            .enumerate()
            .map(|(index, (name, address, kind, len))| {
                let mut location = Address::absolute(address);
                if address == Self::POINTER_ROOT {
                    location.offsets = Self::POINTER_OFFSETS.to_vec();
                }
                Ok(TableEntry {
                    id: index as u64 + 1,
                    description: name.into(),
                    address: Some(location),
                    value_type: Some(ValueType::new(kind, len)?),
                    ..Default::default()
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Table {
            entries,
            ..Default::default()
        })
    }

    /// Write the three tutorial snapshots and the matching address table.
    /// Existing files cause an error. Each output is saved atomically.
    pub fn write(&self, directory: &Path) -> Result<()> {
        let files = [
            ("initial.bin", self.initial()),
            ("damaged.bin", self.damaged()),
            ("relocated.bin", self.relocated()),
        ];
        let table = self.table()?;
        let table_path = directory.join("tutorial.CT");
        fs::create_dir_all(directory)?;
        for path in files
            .iter()
            .map(|(name, _)| directory.join(name))
            .chain([table_path.clone()])
        {
            match path.symlink_metadata() {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("文件已存在：{}", path.display()),
                    )
                    .into());
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        for (name, snapshot) in files {
            snapshot.save(&directory.join(name), false)?;
        }
        table.save(&table_path, false)
    }
}

fn write(bytes: &mut [u8], address: u64, value: &[u8]) {
    let offset = (address - Demo::BASE) as usize;
    bytes[offset..offset + value.len()].copy_from_slice(value);
}

fn write_text(bytes: &mut [u8], address: u64, value: &str) {
    let mut field = [0; Demo::TEXT_LEN];
    field[..value.len()].copy_from_slice(value.as_bytes());
    write(bytes, address, &field);
}

fn write_pointers(bytes: &mut [u8], intermediate: u64, health: u64) {
    let [first, second] = Demo::POINTER_OFFSETS;
    write(bytes, Demo::POINTER_ROOT, &intermediate.to_le_bytes());
    write(
        bytes,
        intermediate + first as u64,
        &(health - second as u64).to_le_bytes(),
    );
}
