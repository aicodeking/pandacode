import { inflateSync } from "node:zlib";

/** Decode Chrome's noninterlaced 8-bit RGB/RGBA screenshots without a second
 * imaging dependency. Reject other PNG types explicitly rather than guessing. */
export function decodePng(buffer) {
  if (buffer.subarray(0, 8).toString("hex") !== "89504e470d0a1a0a")
    throw new Error("Invalid PNG signature");
  let width, height, channels;
  const chunks = [];
  for (let offset = 8; offset + 12 <= buffer.length; ) {
    const length = buffer.readUInt32BE(offset),
      type = buffer.toString("ascii", offset + 4, offset + 8),
      data = buffer.subarray(offset + 8, offset + 8 + length);
    if (offset + length + 12 > buffer.length) throw new Error("Truncated PNG");
    if (type === "IHDR") {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      channels = data[9] === 2 ? 3 : data[9] === 6 ? 4 : 0;
      if (data[8] !== 8 || !channels || data[12] !== 0)
        throw new Error("Unsupported screenshot PNG encoding");
    }
    if (type === "IDAT") chunks.push(data);
    offset += length + 12;
  }
  if (!width || !height || !chunks.length || width * height > 100_000_000)
    throw new Error("Invalid screenshot PNG dimensions");
  const stride = width * channels,
    raw = inflateSync(Buffer.concat(chunks), {
      maxOutputLength: (stride + 1) * height,
    });
  if (raw.length !== (stride + 1) * height)
    throw new Error("Invalid PNG scanline size");
  const pixels = Buffer.alloc(stride * height);
  const paeth = (a, b, c) => {
    const p = a + b - c,
      pa = Math.abs(p - a),
      pb = Math.abs(p - b),
      pc = Math.abs(p - c);
    return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
  };
  for (let y = 0; y < height; y++) {
    const rowStart = y * (stride + 1);
    const filter = raw[rowStart];
    if (filter > 4) throw new Error("Invalid PNG filter");
    const dstStart = y * stride;
    const srcStart = rowStart + 1;
    if (filter === 0) {
      raw.copy(pixels, dstStart, srcStart, srcStart + stride);
    } else if (filter === 1) {
      for (let x = 0; x < stride; x++) {
        const left = x >= channels ? pixels[dstStart + x - channels] : 0;
        pixels[dstStart + x] = (raw[srcStart + x] + left) & 255;
      }
    } else if (filter === 2) {
      for (let x = 0; x < stride; x++) {
        const above = y ? pixels[dstStart + x - stride] : 0;
        pixels[dstStart + x] = (raw[srcStart + x] + above) & 255;
      }
    } else if (filter === 3) {
      for (let x = 0; x < stride; x++) {
        const left = x >= channels ? pixels[dstStart + x - channels] : 0;
        const above = y ? pixels[dstStart + x - stride] : 0;
        pixels[dstStart + x] = (raw[srcStart + x] + ((left + above) >> 1)) & 255;
      }
    } else {
      for (let x = 0; x < stride; x++) {
        const left = x >= channels ? pixels[dstStart + x - channels] : 0;
        const above = y ? pixels[dstStart + x - stride] : 0;
        const upperLeft = y && x >= channels ? pixels[dstStart + x - stride - channels] : 0;
        pixels[dstStart + x] = (raw[srcStart + x] + paeth(left, above, upperLeft)) & 255;
      }
    }
  }
  return { width, height, channels, pixels };
}
/** Masks are CSS-pixel rectangles; screenshots are captured at deviceScale=2.
 *  Expand each mask by `margin` CSS px (default 2) so negative glyph sidebearings,
 *  anti-aliasing fringes, and 0.1px snapshot rounding around a pinned element do not
 *  report false-positive pixel regressions on cross-platform fonts. */
export function comparePngOutsideRegions(
  beforeBuffer,
  afterBuffer,
  regions,
  scale = 2,
  margin = 2,
) {
  const before = decodePng(beforeBuffer),
    after = decodePng(afterBuffer);
  if (before.width !== after.width || before.height !== after.height)
    return {
      dimensionsMatch: false,
      changedPixels: null,
      comparedPixels: 0,
      regressionFree: false,
    };
  const masks = regions.map((r) => ({
    left: Math.floor((r.x - margin) * scale),
    top: Math.floor((r.y - margin) * scale),
    right: Math.ceil((r.x + r.width + margin) * scale),
    bottom: Math.ceil((r.y + r.height + margin) * scale),
  }));
  const width = before.width;
  const height = before.height;
  const bCh = before.channels;
  const aCh = after.channels;
  const bPx = before.pixels;
  const aPx = after.pixels;
  let changedPixels = 0,
    comparedPixels = 0;
  for (let y = 0; y < height; y++) {
    const rowMasks = [];
    for (let m = 0; m < masks.length; m++) {
      const r = masks[m];
      if (y >= r.top && y < r.bottom) rowMasks.push(r);
    }
    const maskCount = rowMasks.length;
    const bRow = y * width * bCh;
    const aRow = y * width * aCh;
    for (let x = 0; x < width; x++) {
      let masked = false;
      for (let m = 0; m < maskCount; m++) {
        const r = rowMasks[m];
        if (x >= r.left && x < r.right) {
          masked = true;
          break;
        }
      }
      if (masked) continue;
      comparedPixels++;
      const i = bRow + x * bCh,
        j = aRow + x * aCh;
      const bAlpha = bCh === 3 ? 255 : bPx[i + 3];
      const aAlpha = aCh === 3 ? 255 : aPx[j + 3];
      if (
        bPx[i] !== aPx[j] ||
        bPx[i + 1] !== aPx[j + 1] ||
        bPx[i + 2] !== aPx[j + 2] ||
        bAlpha !== aAlpha
      )
        changedPixels++;
    }
  }
  return {
    dimensionsMatch: true,
    changedPixels,
    comparedPixels,
    regressionFree: changedPixels === 0,
  };
}
