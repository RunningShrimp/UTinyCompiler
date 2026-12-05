pub(super) const GO_STD_MATH_BITS: &str = r#"package bits

const UintSize = 64

func OnesCount64(x uint64) int {
    c := 0
    for x != 0 {
        x = x & (x - 1)
        c = c + 1
    }
    return c
}

func OnesCount32(x uint32) int { return OnesCount64(uint64(x)) }
func OnesCount16(x uint16) int { return OnesCount64(uint64(x)) }
func OnesCount8(x uint8) int   { return OnesCount64(uint64(x)) }
func OnesCount(x uint) int     { return OnesCount64(uint64(x)) }

func LeadingZeros64(x uint64) int {
    if x == 0 {
        return 64
    }
    n := 0
    for i := 63; i >= 0; i-- {
        if (x>>uint(i))&1 != 0 {
            return n
        }
        n = n + 1
    }
    return 64
}

func LeadingZeros32(x uint32) int { return LeadingZeros64(uint64(x)) - 32 }
func LeadingZeros16(x uint16) int { return LeadingZeros64(uint64(x)) - 48 }
func LeadingZeros8(x uint8) int   { return LeadingZeros64(uint64(x)) - 56 }
func LeadingZeros(x uint) int     { return LeadingZeros64(uint64(x)) }

func TrailingZeros64(x uint64) int {
    if x == 0 {
        return 64
    }
    n := 0
    for n < 64 && (x>>uint(n))&1 == 0 {
        n = n + 1
    }
    return n
}

func TrailingZeros32(x uint32) int {
    if x == 0 {
        return 32
    }
    return TrailingZeros64(uint64(x))
}

func TrailingZeros16(x uint16) int {
    if x == 0 {
        return 16
    }
    return TrailingZeros64(uint64(x))
}

func TrailingZeros8(x uint8) int {
    if x == 0 {
        return 8
    }
    return TrailingZeros64(uint64(x))
}

func TrailingZeros(x uint) int { return TrailingZeros64(uint64(x)) }

func Len64(x uint64) int { return 64 - LeadingZeros64(x) }
func Len32(x uint32) int { return 32 - LeadingZeros32(x) }
func Len16(x uint16) int { return 16 - LeadingZeros16(x) }
func Len8(x uint8) int   { return 8 - LeadingZeros8(x) }
func Len(x uint) int     { return Len64(uint64(x)) }

func RotateLeft64(x uint64, k int) uint64 {
    s := uint(k & 63)
    return (x << s) | (x >> (64 - s))
}

func RotateLeft32(x uint32, k int) uint32 {
    s := uint(k & 31)
    return (x << s) | (x >> (32 - s))
}

func RotateLeft16(x uint16, k int) uint16 {
    s := uint(k & 15)
    return (x << s) | (x >> (16 - s))
}

func RotateLeft8(x uint8, k int) uint8 {
    s := uint(k & 7)
    return (x << s) | (x >> (8 - s))
}

func RotateLeft(x uint, k int) uint { return uint(RotateLeft64(uint64(x), k)) }

func ReverseBytes16(x uint16) uint16 {
    return (x << 8) | (x >> 8)
}

func ReverseBytes32(x uint32) uint32 {
    return ((x & 0x000000ff) << 24) | ((x & 0x0000ff00) << 8) | ((x & 0x00ff0000) >> 8) | ((x & 0xff000000) >> 24)
}

func ReverseBytes64(x uint64) uint64 {
    lo := uint64(ReverseBytes32(uint32(x)))
    hi := uint64(ReverseBytes32(uint32(x >> 32)))
    return (lo << 32) | hi
}
"#;

pub(super) const GO_STD_HASH: &str = r#"package hash

type Hash interface {
    Write(p []byte) (int, error)
    Sum(b []byte) []byte
    Reset()
    Size() int
    BlockSize() int
}

type Hash32 interface {
    Write(p []byte) (int, error)
    Sum(b []byte) []byte
    Reset()
    Size() int
    BlockSize() int
    Sum32() uint32
}

type Hash64 interface {
    Write(p []byte) (int, error)
    Sum(b []byte) []byte
    Reset()
    Size() int
    BlockSize() int
    Sum64() uint64
}
"#;

pub(super) const GO_STD_ENCODING_BINARY: &str = r#"package binary

type ByteOrder interface {
    Uint16(b []byte) uint16
    Uint32(b []byte) uint32
    Uint64(b []byte) uint64
    PutUint16(b []byte, v uint16)
    PutUint32(b []byte, v uint32)
    PutUint64(b []byte, v uint64)
}

type littleEndian struct{}
type bigEndian struct{}

var LittleEndian littleEndian
var BigEndian bigEndian

func (littleEndian) Uint16(b []byte) uint16 {
    return uint16(b[0]) | (uint16(b[1]) << 8)
}

func (littleEndian) PutUint16(b []byte, v uint16) {
    b[0] = byte(v)
    b[1] = byte(v >> 8)
}

func (littleEndian) Uint32(b []byte) uint32 {
    return uint32(b[0]) | (uint32(b[1]) << 8) | (uint32(b[2]) << 16) | (uint32(b[3]) << 24)
}

func (littleEndian) PutUint32(b []byte, v uint32) {
    b[0] = byte(v)
    b[1] = byte(v >> 8)
    b[2] = byte(v >> 16)
    b[3] = byte(v >> 24)
}

func (littleEndian) Uint64(b []byte) uint64 {
    lo := uint64(b[0]) | (uint64(b[1]) << 8) | (uint64(b[2]) << 16) | (uint64(b[3]) << 24)
    hi := uint64(b[4]) | (uint64(b[5]) << 8) | (uint64(b[6]) << 16) | (uint64(b[7]) << 24)
    return lo | (hi << 32)
}

func (littleEndian) PutUint64(b []byte, v uint64) {
    b[0] = byte(v)
    b[1] = byte(v >> 8)
    b[2] = byte(v >> 16)
    b[3] = byte(v >> 24)
    b[4] = byte(v >> 32)
    b[5] = byte(v >> 40)
    b[6] = byte(v >> 48)
    b[7] = byte(v >> 56)
}

func (bigEndian) Uint16(b []byte) uint16 {
    return uint16(b[1]) | (uint16(b[0]) << 8)
}

func (bigEndian) PutUint16(b []byte, v uint16) {
    b[0] = byte(v >> 8)
    b[1] = byte(v)
}

func (bigEndian) Uint32(b []byte) uint32 {
    return uint32(b[3]) | (uint32(b[2]) << 8) | (uint32(b[1]) << 16) | (uint32(b[0]) << 24)
}

func (bigEndian) PutUint32(b []byte, v uint32) {
    b[0] = byte(v >> 24)
    b[1] = byte(v >> 16)
    b[2] = byte(v >> 8)
    b[3] = byte(v)
}

func (bigEndian) Uint64(b []byte) uint64 {
    hi := uint64(b[3]) | (uint64(b[2]) << 8) | (uint64(b[1]) << 16) | (uint64(b[0]) << 24)
    lo := uint64(b[7]) | (uint64(b[6]) << 8) | (uint64(b[5]) << 16) | (uint64(b[4]) << 24)
    return (hi << 32) | lo
}

func (bigEndian) PutUint64(b []byte, v uint64) {
    b[0] = byte(v >> 56)
    b[1] = byte(v >> 48)
    b[2] = byte(v >> 40)
    b[3] = byte(v >> 32)
    b[4] = byte(v >> 24)
    b[5] = byte(v >> 16)
    b[6] = byte(v >> 8)
    b[7] = byte(v)
}
"#;
