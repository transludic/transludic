//! Sizes and offsets as a C compiler for a given target computes them, from the registry alone.

use super::registry::{Kind, Registry, Scalar, Struct, TypeRef};

/// What differs between the targets for Vulkan's types.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub pointer: u64,
    /// The alignment of 64-bit integers, and so of non-dispatchable handles.
    pub align64: u64,
}

/// 64-bit Windows; x86-64 Linux and 64-bit ARM have the same numbers.
pub const WIN64: Target = Target {
    pointer: 8,
    align64: 8,
};
/// 32-bit Windows. (32-bit Linux aligns 64-bit integers to 4.) Only checked so far.
#[allow(dead_code)]
pub const WIN32: Target = Target {
    pointer: 4,
    align64: 8,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub size: u64,
    pub align: u64,
}

/// One member as it is stored: bit fields that share a unit are one, their names joined.
#[derive(Clone, Debug)]
pub struct Placed {
    pub name: String,
    pub ty: TypeRef,
    pub offset: u64,
    /// C has no offsetof for it.
    #[allow(
        dead_code,
        reason = "read by tests/layout.rs, which compiles this file too"
    )]
    pub bits: bool,
}

fn square(n: u64) -> Shape {
    Shape { size: n, align: n }
}

impl Target {
    pub fn of(&self, r: &Registry, ty: &TypeRef) -> Shape {
        let one = if ty.pointers.is_empty() {
            self.of_name(r, &ty.base)
        } else {
            square(self.pointer)
        };
        Shape {
            size: one.size * ty.dims.iter().product::<u64>(),
            align: one.align,
        }
    }

    pub fn of_name(&self, r: &Registry, name: &str) -> Shape {
        let wide = Shape {
            size: 8,
            align: self.align64,
        };
        match &r.types[name] {
            Kind::Scalar(s) => match s {
                Scalar::Char | Scalar::I8 | Scalar::U8 => square(1),
                Scalar::I16 | Scalar::U16 => square(2),
                Scalar::I32 | Scalar::U32 | Scalar::F32 => square(4),
                Scalar::I64 | Scalar::U64 | Scalar::F64 => wide,
                Scalar::Size | Scalar::Pointer | Scalar::HostLong => square(self.pointer),
            },
            Kind::Handle { dispatchable: true } | Kind::FuncPointer => square(self.pointer),
            Kind::Handle { .. } | Kind::Enum { wide: true, .. } => wide,
            Kind::Enum { .. } => square(4),
            Kind::Alias(t) => self.of(r, t),
            Kind::Struct(s) => self.place(r, s).0,
            Kind::Opaque | Kind::External => panic!("vk.xml: {name} has no size"),
        }
    }

    pub fn place(&self, r: &Registry, s: &Struct) -> (Shape, Vec<Placed>) {
        let mut out: Vec<Placed> = Vec::new();
        let (mut end, mut align) = (0u64, 1);
        // The unit of bit fields the last member began: bits still free, and its size.
        let mut unit = (0, 0);
        for f in &s.fields {
            let shape = self.of(r, &f.ty);
            if let Some(bits) = f.bits
                && unit.1 == shape.size
                && unit.0 >= bits
                && let Some(last) = out.last_mut()
            {
                unit.0 -= bits;
                last.name = format!("{}_{}", last.name, f.name);
                continue;
            }
            let offset = match s.union {
                true => 0,
                false => end.next_multiple_of(shape.align),
            };
            end = end.max(offset + shape.size);
            align = align.max(shape.align);
            unit = match f.bits {
                Some(bits) => (shape.size as u32 * 8 - bits, shape.size),
                None => (0, 0),
            };
            out.push(Placed {
                name: f.name.clone(),
                ty: f.ty.clone(),
                offset,
                bits: f.bits.is_some(),
            });
        }
        let shape = Shape {
            size: end.next_multiple_of(align),
            align,
        };
        (shape, out)
    }
}
