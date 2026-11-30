//! The DSP-1 commands. Each takes its input words and fills its output
//! words; the projection state set by `Parameter` and the three
//! attitude matrices persist in [`State`].
//!
//! Formulas follow the reverse-engineered DSP-1 routines (see the crate
//! docs). Angles are 16-bit (`$10000` = one turn), vectors and matrix
//! entries Q15 or plain 16-bit integers.

use crate::math::{
    DATA_ROM, cos, inverse, mul, mul32, normalize, normalize_double, shift_r, sin, truncate,
};

/// Zenith angle limits of `Parameter`, indexed by minus the exponent of
/// the normalized eye height.
const MAX_AZS_EXP: [i16; 16] = [
    0x38B4, 0x38B7, 0x38BA, 0x38BE, 0x38C0, 0x38C4, 0x38C7, 0x38CA, 0x38CE, 0x38D0, 0x38D4, 0x38D7,
    0x38DA, 0x38DD, 0x38E0, 0x38E4,
];

/// Value returned by the ROM version command `$2F` (`$0100` = DSP-1 and
/// DSP-1A, `$0101` = DSP-1B).
pub const ROM_VERSION: i16 = 0x0100;

/// Persistent registers shared between commands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    /// Attitude matrices A, B, C (commands `$01`, `$11`, `$21`).
    pub matrix: [[[i16; 3]; 3]; 3],
    // Projection state from `Parameter` (`$02`).
    pub centre_x: i16,
    pub centre_y: i16,
    pub v_offset: i16,
    pub vplane_c: i16,
    pub vplane_e: i16,
    pub sin_aas: i16,
    pub cos_aas: i16,
    pub sin_azs: i16,
    pub cos_azs: i16,
    pub sin_azs_clip: i16,
    pub cos_azs_clip: i16,
    pub sec_azs_c1: i16,
    pub sec_azs_e1: i16,
    pub sec_azs_c2: i16,
    pub sec_azs_e2: i16,
    pub nx: i16,
    pub ny: i16,
    pub nz: i16,
    pub gx: i16,
    pub gy: i16,
    pub gz: i16,
    pub c_les: i16,
    pub e_les: i16,
    pub g_les: i16,
}

fn w(x: i16) -> i32 {
    i32::from(x)
}

/// `$00`: `a * b >> 15`.
pub(crate) fn multiply(i: &[i16], o: &mut [i16]) {
    o[0] = mul(w(i[0]), w(i[1]));
}

/// `$20`: `(a * b >> 15) + 1`.
pub(crate) fn multiply2(i: &[i16], o: &mut [i16]) {
    o[0] = mul(w(i[0]), w(i[1])).wrapping_add(1);
}

/// `$10`: reciprocal of `coefficient * 2^exponent`.
pub(crate) fn inverse_cmd(i: &[i16], o: &mut [i16]) {
    let (c, e) = inverse(i[0], i[1]);
    o[0] = c;
    o[1] = e;
}

/// `$04`: `(r sin a, r cos a)`.
pub(crate) fn triangle(i: &[i16], o: &mut [i16]) {
    let (angle, radius) = (i[0], i[1]);
    o[0] = mul(w(sin(angle)), w(radius));
    o[1] = mul(w(cos(angle)), w(radius));
}

/// `$08`: `2 (x^2 + y^2 + z^2)` as a 32-bit value, low word first.
pub(crate) fn radius(i: &[i16], o: &mut [i16]) {
    let r = sum_squares(i).wrapping_shl(1);
    o[0] = r as i16;
    o[1] = (r >> 16) as i16;
}

fn sum_squares(i: &[i16]) -> i32 {
    let (x, y, z) = (w(i[0]), w(i[1]), w(i[2]));
    (x * x).wrapping_add(y * y).wrapping_add(z * z)
}

/// `$18`: `(x^2 + y^2 + z^2 - r^2) >> 15`; `$38` adds one.
pub(crate) fn range(i: &[i16], o: &mut [i16], plus_one: bool) {
    let r = w(i[3]);
    let d = (sum_squares(i).wrapping_sub(r * r) >> 15) as i16;
    o[0] = if plus_one { d.wrapping_add(1) } else { d };
}

/// `$28`: `sqrt(x^2 + y^2 + z^2)`, by table interpolation (the DSP-1B
/// routine; DSP-1/1A have a bug here that is not modeled).
pub(crate) fn distance(i: &[i16], o: &mut [i16]) {
    let radius = sum_squares(i);
    if radius == 0 {
        o[0] = 0;
        return;
    }
    let (mut c, e) = normalize_double(radius);
    if e & 1 != 0 {
        c = mul(w(c), 0x4000);
    }
    let pos = usize::from(mul(w(c), 0x0040) as u16 & 0x3FF);
    let node1 = DATA_ROM.get(0xD5 + pos).map_or(0, |&v| v as i16);
    let node2 = DATA_ROM.get(0xD6 + pos).map_or(0, |&v| v as i16);
    let r = (((w(node2) - w(node1)) * (w(c) & 0x1FF)) >> 9) + w(node1);
    o[0] = (r as i16) >> (e >> 1).clamp(0, 15);
}

/// `$0C`: 2D rotation of `(x, y)` by angle `a`.
pub(crate) fn rotate(i: &[i16], o: &mut [i16]) {
    let (a, x1, y1) = (i[0], w(i[1]), w(i[2]));
    let (s, c) = (w(sin(a)), w(cos(a)));
    o[0] = (mul32(y1, s) + mul32(x1, c)) as i16;
    o[1] = (mul32(y1, c) - mul32(x1, s)) as i16;
}

/// `$1C`: 3D rotation of `(x, y, z)` around Z, then Y, then X. Inputs:
/// angles Z, Y, X, then the vector.
pub(crate) fn polar(i: &[i16], o: &mut [i16]) {
    let (az, ay, ax) = (i[0], i[1], i[2]);
    let (mut x, mut y, mut z) = (w(i[3]), w(i[4]), w(i[5]));
    let (s, c) = (w(sin(az)), w(cos(az)));
    let x1 = (mul32(y, s) + mul32(x, c)) as i16;
    let y1 = (mul32(y, c) - mul32(x, s)) as i16;
    x = w(x1);
    y = w(y1);
    let (s, c) = (w(sin(ay)), w(cos(ay)));
    let z1 = (mul32(x, s) + mul32(z, c)) as i16;
    let x1 = (mul32(x, c) - mul32(z, s)) as i16;
    z = w(z1);
    let (s, c) = (w(sin(ax)), w(cos(ax)));
    let y1 = (mul32(z, s) + mul32(y, c)) as i16;
    let z1 = (mul32(z, c) - mul32(y, s)) as i16;
    o[0] = x1;
    o[1] = y1;
    o[2] = z1;
}

impl State {
    /// `$01`/`$11`/`$21`: attitude matrix `n` from scale `m` and the
    /// rotation angles Z, Y, X.
    pub(crate) fn attitude(&mut self, n: usize, i: &[i16]) {
        let m = w(i[0] >> 1);
        let (sz, cz) = (w(sin(i[1])), w(cos(i[1])));
        let (sy, cy) = (w(sin(i[2])), w(cos(i[2])));
        let (sx, cx) = (w(sin(i[3])), w(cos(i[3])));
        let (msz, mcz) = (mul32(m, sz), mul32(m, cz));
        let t = &mut self.matrix[n];
        t[0][0] = mul32(mcz, cy) as i16;
        t[0][1] = (-mul32(msz, cy)) as i16;
        t[0][2] = mul32(m, sy) as i16;
        t[1][0] = (mul32(msz, cx) + mul32(mul32(mcz, sx), sy)) as i16;
        t[1][1] = (mul32(mcz, cx) - mul32(mul32(msz, sx), sy)) as i16;
        t[1][2] = (-mul32(mul32(m, sx), cy)) as i16;
        t[2][0] = (mul32(msz, sx) - mul32(mul32(mcz, cx), sy)) as i16;
        t[2][1] = (mul32(mcz, sx) + mul32(mul32(msz, cx), sy)) as i16;
        t[2][2] = mul32(mul32(m, cx), cy) as i16;
    }

    /// `$0D`/`$1D`/`$2D`: global -> object coordinates (matrix times
    /// vector), `(x, y, z) -> (f, l, u)`.
    pub(crate) fn objective(&self, n: usize, i: &[i16], o: &mut [i16]) {
        let t = &self.matrix[n];
        for (row, out) in t.iter().zip(o.iter_mut()) {
            *out = (0..3)
                .map(|k| mul32(w(i[k]), w(row[k])))
                .fold(0i32, i32::wrapping_add) as i16;
        }
    }

    /// `$03`/`$13`/`$23`: object -> global coordinates (transposed
    /// matrix times vector), `(f, l, u) -> (x, y, z)`.
    pub(crate) fn subjective(&self, n: usize, i: &[i16], o: &mut [i16]) {
        let t = &self.matrix[n];
        for (col, out) in o.iter_mut().enumerate().take(3) {
            *out = (0..3)
                .map(|k| mul32(w(i[k]), w(t[k][col])))
                .fold(0i32, i32::wrapping_add) as i16;
        }
    }

    /// `$0B`/`$1B`/`$2B`: inner product of the forward row of matrix
    /// `n` with a vector.
    pub(crate) fn scalar(&self, n: usize, i: &[i16], o: &mut [i16]) {
        let row = &self.matrix[n][0];
        let s = (0..3)
            .map(|k| w(i[k]).wrapping_mul(w(row[k])))
            .fold(0i32, i32::wrapping_add);
        o[0] = (s >> 15) as i16;
    }

    /// `$02`: projection parameters. Inputs: eye position Fx, Fy, Fz,
    /// distance to the eye Lfe, distance eye -> screen Les, azimuth Aas
    /// and zenith Azs angles. Outputs: Vof (horizon raster offset), Vva
    /// (raster of the vanishing point), Cx, Cy (screen centre on the
    /// ground).
    pub(crate) fn parameter(&mut self, i: &[i16], o: &mut [i16]) {
        let (fx, fy, fz, lfe, les, aas, azs) = (i[0], i[1], i[2], i[3], i[4], i[5], i[6]);
        let mut azs_in = azs;
        let mut azs_clip = azs;

        self.sin_aas = sin(aas);
        self.cos_aas = cos(aas);
        self.sin_azs = sin(azs);
        self.cos_azs = cos(azs);

        self.nx = mul(w(self.sin_azs), -w(self.sin_aas));
        self.ny = mul(w(self.sin_azs), w(self.cos_aas));
        self.nz = mul(w(self.cos_azs), 0x7FFF);

        self.centre_x = fx.wrapping_add(mul(w(lfe), w(self.nx)));
        self.centre_y = fy.wrapping_add(mul(w(lfe), w(self.ny)));
        let centre_z = fz.wrapping_add(mul(w(lfe), w(self.nz)));

        self.gx = self.centre_x.wrapping_sub(mul(w(les), w(self.nx)));
        self.gy = self.centre_y.wrapping_sub(mul(w(les), w(self.ny)));
        self.gz = centre_z.wrapping_sub(mul(w(les), w(self.nz)));

        (self.c_les, self.e_les) = normalize(les, 0);
        self.g_les = les;

        let (mut c, mut e) = normalize(centre_z, 0);
        self.vplane_c = c;
        self.vplane_e = e;

        // Clip the zenith angle so the horizon stays on screen.
        let mut max_azs = MAX_AZS_EXP[usize::from(e.unsigned_abs()).min(15)];
        if azs_clip < 0 {
            max_azs = -max_azs;
            if azs_clip < max_azs + 1 {
                azs_clip = max_azs + 1;
            }
        } else if azs_clip > max_azs {
            azs_clip = max_azs;
        }

        self.sin_azs_clip = sin(azs_clip);
        self.cos_azs_clip = cos(azs_clip);

        (self.sec_azs_c1, self.sec_azs_e1) = inverse(self.cos_azs_clip, 0);
        (c, e) = normalize(mul(w(c), w(self.sec_azs_c1)), e);
        e = e.wrapping_add(self.sec_azs_e1);

        c = mul(w(truncate(c, e)), w(self.sin_azs_clip));
        self.centre_x = self.centre_x.wrapping_add(mul(w(c), w(self.sin_aas)));
        self.centre_y = self.centre_y.wrapping_sub(mul(w(c), w(self.cos_aas)));

        let mut vof: i16 = 0;
        if azs_in != azs_clip || azs_in == max_azs {
            if azs_in == i16::MIN {
                azs_in = -32767;
            }
            let mut d = azs_in.wrapping_sub(max_azs);
            if d >= 0 {
                d -= 1;
            }
            let aux = !(w(d) << 2) as i16;
            let rom = |a: usize| i32::from(DATA_ROM[a]);
            let mut c = mul(w(aux), rom(0x328));
            c = (mul32(w(c), w(aux)) + rom(0x327)) as i16;
            vof = (w(vof) - mul32(mul32(w(c), w(aux)), w(les))) as i16;

            let c = mul(w(aux), w(aux));
            let aux = (mul32(w(c), rom(0x324)) + rom(0x325)) as i16;
            self.cos_azs_clip =
                (w(self.cos_azs_clip) + mul32(mul32(w(c), w(aux)), w(self.cos_azs_clip))) as i16;
        }

        self.v_offset = mul(w(les), w(self.cos_azs_clip));

        let (csec, e) = inverse(self.sin_azs_clip, 0);
        let (c, e) = normalize(self.v_offset, e);
        let (mut c, mut e) = normalize(mul(w(c), w(csec)), e);
        if c == i16::MIN {
            c >>= 1;
            e = e.wrapping_add(1);
        }
        let vva = truncate(-c, e);

        (self.sec_azs_c2, self.sec_azs_e2) = inverse(self.cos_azs_clip, 0);

        o[0] = vof;
        o[1] = vva;
        o[2] = self.centre_x;
        o[3] = self.centre_y;
    }

    /// `$0A`: mode 7 matrix (A, B, C, D) for raster line `vs`.
    pub(crate) fn raster(&self, vs: i16, o: &mut [i16]) {
        let (c, e) = inverse((mul32(w(vs), w(self.sin_azs)) + w(self.v_offset)) as i16, 7);
        let e = e.wrapping_add(self.vplane_e);
        let c1 = mul(w(c), w(self.vplane_c));
        let e1 = e.wrapping_add(self.sec_azs_e2);

        let (c, e) = normalize(c1, e);
        let c = truncate(c, e);
        o[0] = mul(w(c), w(self.cos_aas));
        o[2] = mul(w(c), w(self.sin_aas));

        let (c, e1) = normalize(mul(w(c1), w(self.sec_azs_c2)), e1);
        let c = truncate(c, e1);
        o[1] = mul(w(c), -w(self.sin_aas));
        o[3] = mul(w(c), w(self.cos_aas));
    }

    /// `$06`: projects a world point to screen `(h, v)` and a scale `m`.
    pub(crate) fn project(&self, i: &[i16], o: &mut [i16]) {
        let (px, e4) = normalize_double(w(i[0]) - w(self.gx));
        let (py, e) = normalize_double(w(i[1]) - w(self.gy));
        let (pz, e3) = normalize_double(w(i[2]) - w(self.gz));
        // Halve to keep the scalar products from overflowing.
        let (px, py, pz) = (px >> 1, py >> 1, pz >> 1);
        let (e4, e, e3) = (e4 - 1, e - 1, e3 - 1);

        let ref_e = e.min(e3).min(e4);
        let px = shift_r(px, e4 - ref_e);
        let py = shift_r(py, e - ref_e);
        let pz = shift_r(pz, e3 - ref_e);

        let c11 = -w(mul(w(px), w(self.nx)));
        let c8 = -w(mul(w(py), w(self.ny)));
        let c9 = -w(mul(w(pz), w(self.nz)));
        let c12 = (c11 + c8 + c9) as i16;

        // Denormalize with 32-bit arithmetic.
        let ref_e = 16 - ref_e;
        let mut aux4 = w(c12);
        if ref_e >= 0 {
            aux4 = aux4.wrapping_shl(u32::from(ref_e.unsigned_abs()));
        } else {
            aux4 >>= u32::from(ref_e.unsigned_abs()).min(31);
        }
        if aux4 == -1 {
            aux4 = 0;
        }
        aux4 >>= 1;

        let aux = i32::from(self.g_les as u16).wrapping_add(aux4);
        let (c10, e2) = normalize_double(aux);
        let e2 = 15 - e2;

        let (c4, e4) = inverse(c10, 0);
        let c2 = mul(w(c4), w(self.c_les));

        // H: P along the horizontal screen vector, scaled.
        let c16 = mul(w(px), w(mul(w(self.cos_aas), 0x7FFF)));
        let c20 = mul(w(py), w(mul(w(self.sin_aas), 0x7FFF)));
        let c17 = c16.wrapping_add(c20);
        let c18 = mul(w(c17), w(c2));
        let (c19, e7) = normalize(c18, 0);
        o[0] = truncate(
            c19,
            self.e_les
                .wrapping_sub(e2)
                .wrapping_add(ref_e)
                .wrapping_add(e7),
        );

        // V: P along the vertical screen vector, scaled.
        let c21 = mul(w(px), w(mul(w(self.cos_azs), -w(self.sin_aas))));
        let c22 = mul(w(py), w(mul(w(self.cos_azs), w(self.cos_aas))));
        let c23 = mul(w(pz), w(mul(-w(self.sin_azs), 0x7FFF)));
        let c24 = c21.wrapping_add(c22).wrapping_add(c23);
        let c26 = mul(w(c24), w(c2));
        let (c25, e6) = normalize(c26, 0);
        o[1] = truncate(
            c25,
            self.e_les
                .wrapping_sub(e2)
                .wrapping_add(ref_e)
                .wrapping_add(e6),
        );

        // M: the scale factor divided by 2^7.
        let (c6, e4) = normalize(c2, e4);
        o[2] = truncate(
            c6,
            e4.wrapping_add(self.e_les).wrapping_sub(e2).wrapping_sub(7),
        );
    }

    /// `$0E`: ground coordinates `(x, y)` under screen point `(h, v)`.
    pub(crate) fn target(&self, i: &[i16], o: &mut [i16]) {
        let (h, v) = (i[0], i[1]);
        let (c, e) = inverse((mul32(w(v), w(self.sin_azs)) + w(self.v_offset)) as i16, 8);
        let e = e.wrapping_add(self.vplane_e);
        let c1 = mul(w(c), w(self.vplane_c));
        let e1 = e.wrapping_add(self.sec_azs_e1);

        let h = h.wrapping_shl(8);
        let (c, e) = normalize(c1, e);
        let c = mul(w(truncate(c, e)), w(h));
        let mut x = self.centre_x.wrapping_add(mul(w(c), w(self.cos_aas)));
        let mut y = self.centre_y.wrapping_sub(mul(w(c), w(self.sin_aas)));

        let v = v.wrapping_shl(8);
        let (c, e1) = normalize(mul(w(c1), w(self.sec_azs_c1)), e1);
        let c = mul(w(truncate(c, e1)), w(v));
        x = x.wrapping_add(mul(w(c), -w(self.sin_aas)));
        y = y.wrapping_add(mul(w(c), w(self.cos_aas)));
        o[0] = x;
        o[1] = y;
    }
}

/// `$14`: gyrate. Inputs: Euler angles Zr, Xr, Yr and the rotation
/// rates U, F, L about the object axes. Outputs: the new Zr, Xr, Yr.
pub(crate) fn gyrate(i: &[i16], o: &mut [i16]) {
    let (zr, xr, yr, u, f, l) = (i[0], i[1], i[2], w(i[3]), w(i[4]), i[5]);
    let (sy, cy) = (w(sin(yr)), w(cos(yr)));
    let (csec, esec) = inverse(cos(xr), 0);

    // Rotation around Z.
    let (c, e) = normalize_double((u * cy).wrapping_sub(f * sy));
    let e = esec.wrapping_sub(e);
    let (c, e) = normalize(mul(w(c), w(csec)), e);
    o[0] = zr.wrapping_add(truncate(c, e));

    // Rotation around X.
    o[1] = (w(xr) + mul32(u, sy) + mul32(f, cy)) as i16;

    // Rotation around Y.
    let (c, e) = normalize_double((u * sy).wrapping_add(f * cy));
    let e = esec.wrapping_sub(e);
    let (csin, e) = normalize(sin(xr), e);
    let ctan = mul(w(csec), w(csin));
    let (c, e) = normalize((-mul32(w(c), w(ctan))) as i16, e);
    o[2] = yr.wrapping_add(truncate(c, e)).wrapping_add(l);
}
