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
    const filter = raw[y * (stride + 1)];
    if (filter > 4) throw new Error("Invalid PNG filter");
    for (let x = 0; x < stride; x++) {
      const index = y * stride + x,
        left = x >= channels ? pixels[index - channels] : 0,
        above = y ? pixels[index - stride] : 0,
        upperLeft = y && x >= channels ? pixels[index - stride - channels] : 0;
      const predictor = [
        0,
        left,
        above,
        Math.floor((left + above) / 2),
        paeth(left, above, upperLeft),
      ][filter];
      pixels[index] = (raw[y * (stride + 1) + 1 + x] + predictor) & 255;
    }
  }
  return { width, height, channels, pixels };
}
/** Masks are CSS-pixel rectangles; screenshots are captured at deviceScale=2. */
export function comparePngOutsideRegions(
  beforeBuffer,
  afterBuffer,
  regions,
  scale = 2,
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
    left: Math.floor(r.x * scale),
    top: Math.floor(r.y * scale),
    right: Math.ceil((r.x + r.width) * scale),
    bottom: Math.ceil((r.y + r.height) * scale),
  }));
  let changedPixels = 0,
    comparedPixels = 0;
  for (let y = 0; y < before.height; y++)
    for (let x = 0; x < before.width; x++) {
      if (
        masks.some(
          (r) => x >= r.left && x < r.right && y >= r.top && y < r.bottom,
        )
      )
        continue;
      comparedPixels++;
      const i = (y * before.width + x) * before.channels,
        j = (y * after.width + x) * after.channels;
      if (
        [0, 1, 2, 3].some(
          (c) =>
            (c === 3 && before.channels === 3 ? 255 : before.pixels[i + c]) !==
            (c === 3 && after.channels === 3 ? 255 : after.pixels[j + c]),
        )
      )
        changedPixels++;
    }
  return {
    dimensionsMatch: true,
    changedPixels,
    comparedPixels,
    regressionFree: changedPixels === 0,
  };
}
