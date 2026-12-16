// gl.readPixels into bytes of the program's memory. WebGL 2 takes only the typed array that
// matches the pixel type (WebGL 2 spec 5.14.12 readPixels, the ArrayBufferView type table: FLOAT
// a Float32Array, the packed 32-bit types and UNSIGNED_INT a Uint32Array, ...); any other view is
// INVALID_OPERATION and nothing is read. The program's buffer (a Rust Vec<u8>) needn't be aligned
// for a wider view, so those types read into an aligned array first, then copy its bytes.

type View = Uint8Array | Int8Array | Uint16Array | Int16Array | Uint32Array | Int32Array | Float32Array;
type ViewOf = new (n: number) => View;

/** The typed array WebGL 2's readPixels takes for pixel `type`. */
export function readPixelsArray(type: number): ViewOf {
  switch (type) {
    case 0x1400: // BYTE
      return Int8Array;
    case 0x1402: // SHORT
      return Int16Array;
    case 0x1403: // UNSIGNED_SHORT
    case 0x140b: // HALF_FLOAT
    case 0x8363: // UNSIGNED_SHORT_5_6_5
    case 0x8033: // UNSIGNED_SHORT_4_4_4_4
    case 0x8034: // UNSIGNED_SHORT_5_5_5_1
      return Uint16Array;
    case 0x1404: // INT
      return Int32Array;
    case 0x1405: // UNSIGNED_INT
    case 0x8368: // UNSIGNED_INT_2_10_10_10_REV
    case 0x8c3b: // UNSIGNED_INT_10F_11F_11F_REV
    case 0x8c3e: // UNSIGNED_INT_5_9_9_9_REV
      return Uint32Array;
    case 0x1406: // FLOAT
      return Float32Array;
    default: // UNSIGNED_BYTE (and anything else: WebGL says what's wrong)
      return Uint8Array;
  }
}

/** readPixels of (x, y, w, h) as `format`/`type` into `dst`; the GL error after it (0: none). */
export function readPixelsInto(
  gl: Pick<WebGL2RenderingContext, "readPixels" | "getError">,
  x: number,
  y: number,
  w: number,
  h: number,
  format: number,
  type: number,
  dst: Uint8Array,
): number {
  const Ctor = readPixelsArray(type);
  if (Ctor === Uint8Array) {
    gl.readPixels(x, y, w, h, format, type, dst);
  } else {
    const size = (Ctor as unknown as { BYTES_PER_ELEMENT: number }).BYTES_PER_ELEMENT;
    const tmp = new Ctor(Math.floor(dst.length / size));
    gl.readPixels(x, y, w, h, format, type, tmp);
    dst.set(new Uint8Array(tmp.buffer, 0, tmp.byteLength));
  }
  return gl.getError();
}
