// Little-endian 16-bit fields shared by the H4 and UBX protocols.
export const word = (bytes, offset = 0) => bytes[offset] | (bytes[offset + 1] << 8);
export const le = value => [value & 255, value >>> 8];
