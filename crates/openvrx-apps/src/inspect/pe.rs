//! What the headers of a program or library say (Microsoft's "PE Format").

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// Headers are at the very front, and never larger than this in practice.
const HEADERS: u64 = 64 * 1024;

const MACHINE_I386: u16 = 0x014c;
const MACHINE_AMD64: u16 = 0x8664;
/// Which of the directories behind the headers belongs to .NET.
const DOTNET_DIRECTORY: usize = 14;
/// Bits in .NET's own header: only portable code, and 32-bit on purpose.
const DOTNET_PORTABLE: u32 = 1;
const DOTNET_32_BIT: u32 = 2;

/// What kind of processor code is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Machine {
    /// 64-bit, like OpenVRX.
    X64,
    /// 32-bit.
    X86,
    /// Something this PC can't run, or only with help (ARM, …).
    Other,
}

/// A program or library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Headers {
    /// What it runs as on a 64-bit Windows.
    pub machine: Machine,
    /// Wrapped by Steam's copy protection.
    pub steam_protection: bool,
}

/// Read the headers of `path`; `None` when it isn't a Windows program.
pub(crate) fn headers(path: &Path) -> io::Result<Option<Headers>> {
    let mut data = Vec::new();
    File::open(path)?.take(HEADERS).read_to_end(&mut data)?;
    Ok(parse(&data))
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*data.get(at..)?.first_chunk()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?))
}

/// A section: name, address in memory, size, place in the file.
type Section = ([u8; 8], u32, u32, u32);

fn parse(data: &[u8]) -> Option<Headers> {
    if !data.starts_with(b"MZ") {
        return None;
    }
    let start = u32_at(data, 0x3C)? as usize;
    if data.get(start..)?.get(..4)? != b"PE\0\0" {
        return None;
    }
    let file = start + 4;
    let optional = file + 20;
    let optional_length = usize::from(u16_at(data, file + 16)?);
    let table = optional + optional_length;
    let sections: Vec<Section> = (0..usize::from(u16_at(data, file + 2)?))
        .map_while(|index| {
            let at = table + index * 40;
            Some((*data.get(at..)?.first_chunk()?, u32_at(data, at + 12)?, u32_at(data, at + 16)?, u32_at(data, at + 20)?))
        })
        .collect();
    let machine = match u16_at(data, file)? {
        MACHINE_AMD64 => Machine::X64,
        // .NET programs say "32-bit" even when they run as either.
        MACHINE_I386 if runs_as_either(data, optional, &sections) => Machine::X64,
        MACHINE_I386 => Machine::X86,
        _ => Machine::Other,
    };
    Some(Headers { machine, steam_protection: sections.iter().any(|(name, ..)| name == b".bind\0\0\0") })
}

/// True for a .NET program that wasn't built for 32 bits in particular.
fn runs_as_either(data: &[u8], optional: usize, sections: &[Section]) -> bool {
    let flags = || {
        // The directories follow the fixed part, whose size depends on this.
        let directories = optional + if u16_at(data, optional)? == 0x20B { 112 } else { 96 };
        let count = u32_at(data, directories - 4)? as usize;
        let address = u32_at(data, directories + DOTNET_DIRECTORY * 8)?;
        if count <= DOTNET_DIRECTORY || address == 0 {
            return None;
        }
        let (_, base, _, place) = sections.iter().find(|(_, base, size, _)| (*base..base.saturating_add(*size)).contains(&address))?;
        u32_at(data, (address - base) as usize + *place as usize + 16)
    };
    flags().is_some_and(|flags| flags & DOTNET_PORTABLE != 0 && flags & DOTNET_32_BIT == 0)
}

/// Makes the front of a program for tests; it couldn't run.
#[cfg(test)]
pub(crate) fn sample(machine: Machine, dotnet_flags: Option<u32>, sections: &[&[u8; 8]]) -> Vec<u8> {
    let mut data = vec![0u8; 0x80];
    data[..2].copy_from_slice(b"MZ");
    data[0x3C] = 0x80;
    data.extend(b"PE\0\0");
    let machine = match machine {
        Machine::X64 => MACHINE_AMD64,
        Machine::X86 => MACHINE_I386,
        Machine::Other => 0xAA64,
    };
    data.extend(machine.to_le_bytes());
    data.extend((sections.len() as u16).to_le_bytes());
    data.extend([0; 12]);
    let wide = machine != MACHINE_I386;
    let fixed: usize = if wide { 112 } else { 96 };
    data.extend(((fixed + 16 * 8) as u16).to_le_bytes());
    data.extend([0; 2]);
    let mut optional = vec![0u8; fixed + 16 * 8];
    optional[..2].copy_from_slice(&(if wide { 0x20Bu16 } else { 0x10B }).to_le_bytes());
    optional[fixed - 4..fixed].copy_from_slice(&16u32.to_le_bytes());
    if dotnet_flags.is_some() {
        optional[fixed + DOTNET_DIRECTORY * 8..][..4].copy_from_slice(&0x2008u32.to_le_bytes());
    }
    data.extend(optional);
    for (index, name) in sections.iter().enumerate() {
        data.extend(*name);
        for field in [0x1000, 0x2000 + index as u32 * 0x1000, 0x1000, 0x400 + index as u32 * 0x1000, 0, 0, 0, 0] {
            data.extend(field.to_le_bytes());
        }
    }
    data.resize(0x800, 0);
    if let Some(flags) = dotnet_flags {
        data[0x408 + 16..][..4].copy_from_slice(&flags.to_le_bytes());
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &[&[u8; 8]] = &[b".text\0\0\0", b".rdata\0\0"];

    fn machine(machine: Machine, dotnet: Option<u32>) -> Machine {
        parse(&sample(machine, dotnet, PLAIN)).unwrap().machine
    }

    #[test]
    fn the_kind_of_processor_is_told_apart() {
        assert_eq!(machine(Machine::X64, None), Machine::X64);
        assert_eq!(machine(Machine::X86, None), Machine::X86);
        assert_eq!(machine(Machine::Other, None), Machine::Other);
    }

    #[test]
    fn a_dotnet_program_for_any_processor_runs_as_64_bit() {
        assert_eq!(machine(Machine::X86, Some(DOTNET_PORTABLE)), Machine::X64);
        // "32-bit" and "prefer 32-bit" (0x20000) both set the bit for 32-bit.
        assert_eq!(machine(Machine::X86, Some(DOTNET_PORTABLE | DOTNET_32_BIT)), Machine::X86);
        assert_eq!(machine(Machine::X86, Some(DOTNET_PORTABLE | DOTNET_32_BIT | 0x20000)), Machine::X86);
        // Mixed with ordinary 32-bit code.
        assert_eq!(machine(Machine::X86, Some(0)), Machine::X86);
    }

    #[test]
    fn steams_copy_protection_is_recognised_by_its_section() {
        assert!(!parse(&sample(Machine::X64, None, PLAIN)).unwrap().steam_protection);
        assert!(parse(&sample(Machine::X64, None, &[b".text\0\0\0", b".bind\0\0\0"])).unwrap().steam_protection);
    }

    #[test]
    fn anything_else_is_no_program() {
        assert_eq!(parse(b""), None);
        assert_eq!(parse(b"MZ"), None);
        assert_eq!(parse(b"#!/bin/sh"), None);
        let good = sample(Machine::X86, Some(1), PLAIN);
        for length in 0..good.len() {
            parse(&good[..length]); // no panic, whatever it says
        }
        let mut far = good.clone();
        far[0x3C..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&far), None);
    }

    #[cfg(windows)]
    #[test]
    fn this_program_is_64_bit() {
        let own = headers(&std::env::current_exe().unwrap()).unwrap().unwrap();
        assert_eq!(own, Headers { machine: Machine::X64, steam_protection: false });
    }
}
