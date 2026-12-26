---
description: Confirmed first-pass layout and decoding path for standalone TDU .2DB BMAP textures.
---

# Standalone .2DB texture findings

## Confirmed local samples
The copied 1.66A install contains exactly two standalone `.2DB` files:
- `game/Euro/Bnk/FX/setbush.2DB` — 349600 bytes
- `game/Euro/Bnk/FX/setgrass.2DB` — 174816 bytes

Both start with a TDU BMAP header whose bytes at offset 12 are ASCII `.2DBBMAP`.

For both local samples:
- bytes 32..40 contain the canonical bitmap hash (printable name for these samples);
- little-endian u16 width is at offset 40;
- little-endian u16 height is at offset 42;
- byte 46 is the raw mip count;
- byte 47 currently mirrors the mip count;
- raw little-endian u32 view format is at offset 60 (both FX samples are 55, sRGB-DXT5);
- image data starts at byte 80 (BMAP payload + 0x30); the final 16-byte REAL section is verified on both files as 52 45 41 4C 00 00 00 00 10 00 00 00 10 00 00 00. The older 88/8 split had the same total overhead but an incorrect payload origin.

Observed metadata:
- `SETBUSH`: 1024x256, 7 mips
- `SETGRASS`: 1024x128, 6 mips

The exact payload length between the 80-byte header and 16-byte footer matches the stored BC3/DXT5 mip chain for both samples:
- `SETBUSH`: 349504 bytes
- `SETGRASS`: 174720 bytes

Use the native view format as the compression/color-space contract; the checked exact payload length validates the selected format and stored mip count. Do not infer a texel origin from total overhead alone.

## Implemented path
`tdu-formats::texture_2db` parses this layout and decodes the base mip for BC1, BC3 and RGBA8. It preserves raw `view_format`, array length, header mip bytes and `Texture2Db::is_srgb()` so consumers retain native linear/sRGB sampling semantics. Checked level and chain arithmetic rejects overflow, impossible repeated 1x1 levels and mismatched lengths; decoded allocation is explicitly checked.
`tdu-cli texture-export` writes the decoded base mip as PNG.
`tdu-viewer` uses the same parser/decoder for interactive display.

## World textures inside BNK

The canonical BNK parser exposed 8,671 group-4/subtype-3 `.2DB` entries across the local Hawaii level banks. Their RenderFile/2DB outer layout is compatible with the same `Texture2Db` parser, but their compression/mip contract differs from the two standalone FX samples.

All 8,671 world textures fall into three observed layouts:

- 4,288 × `1024x1024`, header mip bytes `9/9`, file size `699152`, compressed payload `699056`;
- 2,926 × `512x512`, header mip bytes `8/8`, file size `174864`, compressed payload `174768`;
- 1,457 × `256x256`, header mip bytes `7/7`, file size `43792`, compressed payload `43696`.

Each payload exactly matches BC1/DXT1 when one final stored mip level is included beyond the raw header count. The parser tests the literal count then the observed `header + 1` form against the declared format and array length, within the physical floor-halving mip-chain limit. `header_mip_count` preserves the raw value and `mip_count` reports the validated stored chain length.

Corpus validation after this change: 8,671 / 8,671 Hawaii world `.2DB` entries parse successfully. The original standalone `SETGRASS` and `SETBUSH` BC3 path remains covered by tests.

Bytes 32..40 are now confirmed to be the 64-bit BMAP bitmap hash. OpenTDU's `Render2DB::getBitmapHashcode()` reads exactly this first u64 after the BMAP section header, and 2DM layer texture references bind against that value. `Texture2Db::bitmap_hash` is therefore the canonical identity. The existing `name` string is only a printable convenience for hashes whose little-endian bytes happen to encode readable text (such as standalone samples); do not use it as semantic identity.