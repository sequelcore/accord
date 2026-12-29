//! AMD64 COFF. Section-relative addends keep local addresses independent
//! of the linker's placement. No imports or absolute VAs in unwind records.
use super::{Image, Reference, Result, require};

const ADDR64: u16 = 1;
const ADDR32NB: u16 = 3;
const REL32: u16 = 4;
const TEXT: u32 = 0;
const DATA: u32 = 1;
const UNWIND: u32 = 2;

fn word(n: usize) -> Result<[u8; 4]> {
    Ok(u32::try_from(n)
        .map_err(|_| "COFF offset overflow")?
        .to_le_bytes())
}

#[derive(Default)]
struct Section {
    data: Vec<u8>,
    reloc: Vec<u8>,
}
impl Section {
    fn fix(&mut self, at: usize, symbol: u32, kind: u16) -> Result<()> {
        self.reloc.extend(word(at)?);
        self.reloc.extend(symbol.to_le_bytes());
        self.reloc.extend(kind.to_le_bytes());
        Ok(())
    }
    fn rva(&mut self, section: u32, offset: usize) -> Result<()> {
        self.fix(self.data.len(), section, ADDR32NB)?;
        self.data.extend(word(offset)?);
        Ok(())
    }
}

// The shim reserves shadow space and aligns RSP. RCX points at the first
// validated function (Accord main), RDX at the NUL-terminated program name.
fn shim(text: &mut Section, start: u32) -> Result<()> {
    let at = text.data.len();
    text.data.extend([0x48, 0x83, 0xec, 40, 0x48, 0xb9]);
    text.fix(at + 6, TEXT, ADDR64)?;
    text.data.extend([0; 8]);
    text.data.extend([0x48, 0xba]);
    text.fix(at + 16, DATA, ADDR64)?;
    text.data.extend([0; 8]);
    text.data.push(0xe8);
    text.fix(at + 25, start, REL32)?;
    text.data.extend([0; 4]);
    text.data.extend([0x48, 0x83, 0xc4, 40, 0xc3]);
    let b = &text.data[at..];
    require(
        b[..6] == [72, 131, 236, 40, 72, 185]
            && b[6..14] == [0; 8]
            && b[14..16] == [72, 186]
            && b[16..24] == [0; 8]
            && b[24..] == [232, 0, 0, 0, 0, 72, 131, 196, 40, 195],
    )
}

pub(super) fn object(image: Image, name: &str) -> Result<Vec<u8>> {
    require(!name.contains('\0'))?;
    let mut text = Section {
        data: image.bytes,
        ..Section::default()
    };
    let mut data = Section::default();
    data.data.extend(name.as_bytes());
    data.data.push(0);
    let mut pdata = Section::default();
    let mut xdata = Section::default();
    let main = text.data.len();
    let mut symbols = vec![
        (".text", 1, 0),
        (".rdata", 2, 0),
        (".xdata", 4, 0),
        ("main", 1, main),
        ("accord_start", 0, 0),
        (".data", 5, 0),
    ];
    for (at, target) in image.refs {
        let index = match target {
            Reference::Depth => 5,
            Reference::Data(bytes) => {
                data.data.resize(data.data.len().next_multiple_of(8), 0);
                text.data[at..at + 4].copy_from_slice(&word(data.data.len())?);
                data.data.extend(bytes);
                DATA
            }
            Reference::External(sym) => {
                symbols.iter().position(|s| s.0 == sym).unwrap_or_else(|| {
                    symbols.push((sym, 0, 0));
                    symbols.len() - 1
                }) as u32
            }
        };
        text.fix(at, index, REL32)?;
    }
    shim(&mut text, 4)?;
    for (i, &begin) in image.entries.iter().enumerate() {
        pdata.rva(TEXT, begin)?;
        pdata.rva(TEXT, image.entries.get(i + 1).copied().unwrap_or(main))?;
        pdata.rva(UNWIND, xdata.data.len())?;
        // push rbp ends at 1, sub rsp,imm32 at 11. RSP stays fixed
        // throughout the body so no SET_FPREG is needed. Codes descend.
        let units = image.layouts[i].frame / 8;
        if units <= 16 {
            xdata
                .data
                .extend([1, 11, 2, 0, 11, ((units - 1) as u8) << 4 | 2, 1, 0x50]);
        } else {
            xdata.data.extend([1, 11, 3, 0, 11, 1]);
            xdata.data.extend((units as u16).to_le_bytes());
            xdata.data.extend([1, 0x50, 0, 0]);
        }
    }
    pdata.rva(TEXT, main)?;
    pdata.rva(TEXT, text.data.len())?;
    pdata.rva(UNWIND, xdata.data.len())?;
    xdata.data.extend([1, 4, 1, 0, 4, 0x42, 0, 0]);

    let mut out = vec![0; 20 + 5 * 40];
    out[..4].copy_from_slice(&[0x64, 0x86, 5, 0]);
    for (i, (name, flags, s)) in [
        (".text", 0x60500020u32, text),
        (".rdata", 0x40400040, data),
        (".pdata", 0x40300040, pdata),
        (".xdata", 0x40300040, xdata),
        (
            ".data",
            0xc0300040,
            Section {
                data: vec![0; 4],
                ..Section::default()
            },
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let pos = out.len();
        let h = &mut out[20 + i * 40..][..40];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[16..20].copy_from_slice(&word(s.data.len())?);
        h[20..24].copy_from_slice(&word(pos)?);
        if !s.reloc.is_empty() {
            let count = s.reloc.len() / 10;
            require(count < 65535)?;
            h[24..28].copy_from_slice(&word(pos + s.data.len())?);
            h[32..34].copy_from_slice(&(count as u16).to_le_bytes());
        }
        h[36..40].copy_from_slice(&flags.to_le_bytes());
        out.extend(s.data);
        out.extend(s.reloc);
    }
    let table = word(out.len())?;
    out[8..12].copy_from_slice(&table);
    out[12..16].copy_from_slice(&word(symbols.len())?);
    let mut strings = vec![0; 4];
    for (name, section, value) in symbols {
        let mut field = [0; 8];
        if name.len() <= 8 {
            field[..name.len()].copy_from_slice(name.as_bytes());
        } else {
            field[4..].copy_from_slice(&word(strings.len())?);
            strings.extend(name.as_bytes());
            strings.push(0);
        }
        out.extend(field);
        out.extend(word(value)?);
        out.extend([
            section,
            0,
            0,
            0,
            if section == 0 || name == "main" { 2 } else { 3 },
            0,
        ]);
    }
    out.extend(word(strings.len())?);
    out.extend(&strings[4..]);
    word(out.len())?;
    Ok(out)
}
