// CopperWave 3D Yee-grid FDTD compute kernels (Stage 2: CPML).
//
// Storage layout (structure of arrays, FP32, 4-byte aligned):
//   binding 0  sim_params  (uniform, dynamic offset per timestep)
//   binding 1  Ex          array<f32> read_write
//   binding 2  Ey          array<f32> read_write
//   binding 3  Ez          array<f32> read_write
//   binding 4  Hx          array<f32> read_write
//   binding 5  Hy          array<f32> read_write
//   binding 6  Hz          array<f32> read_write
//   binding 7  materials   array<u32> read (16 x 2-bit material IDs per word)
//   binding 8  psi         array<f32> read_write (compact face-only CPML slabs)
//   binding 9  cpml_coeffs uniform (electric/magnetic per-axis LUTs)
//
// Field arrays use a halo-padded, row-aligned layout. A thread at interior
// cell (x, y, z) addresses:
//   i = (x + halo_x) + sx * ((y + halo_y) + sy * (z + halo_z))
// where halo_x = 8 and sx is a multiple of 8, so each 16-lane x row access
// starts on a 32-byte sector boundary and covers two full sectors. Ghost
// layers remain zero, which enforces the high-side PEC walls; the low-side
// walls are enforced explicitly after the E update.
//
// Architecture:
//   * `update_h` and `update_e` are the clean Stage 1 interior Yee passes over
//     the full grid. They contain no CPML branches and no psi accesses.
//   * CPML is applied by 12 dedicated boundary-slab entry points (six faces
//     for H, six for E). Each face dispatch corrects only the two field
//     components whose curl contains a derivative normal to that face. Edge
//     and corner cells therefore receive additive, non-overlapping per-axis
//     corrections from the two or three faces that meet there.
//   * Face dispatches use a flattened 1D @workgroup_size(256) mapping so every
//     lane is active and psi accesses are strictly linear in the face slab.
//   * Auxiliary psi storage is compact and face-only: 24 slabs (two faces x
//     four terms x three axes) of N * cross-section FP32 elements, never a
//     full-grid array.
//   * Electric and magnetic CPML profiles are staggered by half a cell to
//     match the Yee lattice (E low slabs occupy coordinates 1..N, H low slabs
//     0..N-1; high slabs occupy extent-N..extent-1).
//
// Material IDs: 0 vacuum (eps_r=1), 1 FR-4 (eps_r=4.4), 2 PEC/copper, 3 reserved.

const MATERIALS_PER_WORD: u32 = 16u;
const MATERIAL_MASK: u32 = 3u;
const MAT_FR4: u32 = 1u;
const MAT_PEC: u32 = 2u;
const FR4_EPS_R: f32 = 4.4;

struct SimParams {
    nx: u32,
    ny: u32,
    nz: u32,
    sx: u32,
    sy: u32,
    sz: u32,
    halo_x: u32,
    halo_y: u32,
    halo_z: u32,
    source_x: u32,
    source_y: u32,
    source_z: u32,
    ce_base: f32,
    ch: f32,
    source_ez: f32,
    reserved: f32,
    cpml_cells: u32,
    time_slot: u32,
    dx_m: f32,
    port_source_voltage: f32,
    reserved0: f32,
    reserved1: f32,
    reserved2: f32,
    reserved3: f32,
};

struct CpmlCoeffs {
    e_x: array<vec4<f32>, 32>,
    e_y: array<vec4<f32>, 32>,
    e_z: array<vec4<f32>, 32>,
    h_x: array<vec4<f32>, 32>,
    h_y: array<vec4<f32>, 32>,
    h_z: array<vec4<f32>, 32>,
};

@group(0) @binding(0) var<uniform> params: SimParams;
@group(0) @binding(1) var<storage, read_write> ex: array<f32>;
@group(0) @binding(2) var<storage, read_write> ey: array<f32>;
@group(0) @binding(3) var<storage, read_write> ez: array<f32>;
@group(0) @binding(4) var<storage, read_write> hx: array<f32>;
@group(0) @binding(5) var<storage, read_write> hy: array<f32>;
@group(0) @binding(6) var<storage, read_write> hz: array<f32>;
@group(0) @binding(7) var<storage, read> materials: array<u32>;
@group(0) @binding(8) var<storage, read_write> psi: array<f32>;
@group(0) @binding(9) var<uniform> cpml_coeffs: CpmlCoeffs;

fn inside_grid(gid: vec3<u32>) -> bool {
    return (gid.x < params.nx) && (gid.y < params.ny) && (gid.z < params.nz);
}

fn padded_index(x: u32, y: u32, z: u32) -> u32 {
    let px = x + params.halo_x;
    let py = y + params.halo_y;
    let pz = z + params.halo_z;
    return px + params.sx * (py + params.sy * pz);
}

fn unpack_material(linear_cell: u32) -> u32 {
    let word = materials[linear_cell >> 4u];
    let shift = (linear_cell & (MATERIALS_PER_WORD - 1u)) * 2u;
    return (word >> shift) & MATERIAL_MASK;
}

fn relative_permittivity(mat: u32) -> f32 {
    switch mat {
        case MAT_FR4: {
            return FR4_EPS_R;
        }
        default: {
            return 1.0;
        }
    }
}

// ============================================================================
// Stage 1 interior passes (no CPML branching, no psi access)
// ============================================================================

// Faraday's law: H^(n+1/2) = H^(n-1/2) - (dt / mu0) * curl(E^n).
@compute @workgroup_size(16, 8, 2)
fn update_h(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!inside_grid(gid)) {
        return;
    }

    let sx = params.sx;
    let sxy = sx * params.sy;
    let i = padded_index(gid.x, gid.y, gid.z);

    let ex_c = ex[i];
    let ey_c = ey[i];
    let ez_c = ez[i];

    let hx_c = hx[i];
    let hy_c = hy[i];
    let hz_c = hz[i];

    let ch = params.ch;

    // Hx(i, j, k): curl(E)_x = dEz/dy - dEy/dz
    let hx_next = hx_c - ch * ((ez[i + sx] - ez_c) - (ey[i + sxy] - ey_c));
    // Hy(i, j, k): curl(E)_y = dEx/dz - dEz/dx
    let hy_next = hy_c - ch * ((ex[i + sxy] - ex_c) - (ez[i + 1u] - ez_c));
    // Hz(i, j, k): curl(E)_z = dEy/dx - dEx/dy
    let hz_next = hz_c - ch * ((ey[i + 1u] - ey_c) - (ex[i + sx] - ex_c));

    hx[i] = hx_next;
    hy[i] = hy_next;
    hz[i] = hz_next;
}

// Ampere-Maxwell law: E^(n+1) = E^n + (dt / (eps0 * eps_r)) * curl(H^(n+1/2)).
@compute @workgroup_size(16, 8, 2)
fn update_e(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!inside_grid(gid)) {
        return;
    }

    let x = gid.x;
    let y = gid.y;
    let z = gid.z;

    let sx = params.sx;
    let sxy = sx * params.sy;
    let i = padded_index(x, y, z);

    let linear_cell = x + params.nx * (y + params.ny * z);
    let mat = unpack_material(linear_cell);

    if (mat == MAT_PEC) {
        ex[i] = 0.0;
        ey[i] = 0.0;
        ez[i] = 0.0;
        return;
    }

    let ce = params.ce_base / relative_permittivity(mat);

    let hx_c = hx[i];
    let hy_c = hy[i];
    let hz_c = hz[i];

    let ex_c = ex[i];
    let ey_c = ey[i];
    let ez_c = ez[i];

    // Ex(i, j, k): curl(H)_x = dHz/dy - dHy/dz
    var ex_next = ex_c + ce * ((hz_c - hz[i - sx]) - (hy_c - hy[i - sxy]));
    // Ey(i, j, k): curl(H)_y = dHx/dz - dHz/dx
    var ey_next = ey_c + ce * ((hx_c - hx[i - sxy]) - (hz_c - hz[i - 1u]));
    // Ez(i, j, k): curl(H)_z = dHy/dx - dHx/dy
    var ez_next = ez_c + ce * ((hy_c - hy[i - 1u]) - (hx_c - hx[i - sx]));

    if ((x == params.source_x) && (y == params.source_y) && (z == params.source_z)) {
        ez_next = ez_next + params.source_ez;
    }

    // Low-side PEC walls (x = 0, y = 0, z = 0 planes). The high-side walls
    // (x = nx, y = ny, z = nz) are enforced by the zero-initialized ghost
    // layers which are never written by any invocation.
    if (x == 0u) {
        ey_next = 0.0;
        ez_next = 0.0;
    }
    if (y == 0u) {
        ex_next = 0.0;
        ez_next = 0.0;
    }
    if (z == 0u) {
        ex_next = 0.0;
        ey_next = 0.0;
    }

    ex[i] = ex_next;
    ey[i] = ey_next;
    ez[i] = ez_next;
}

// ============================================================================
// CPML helpers and flattened boundary-slab correction kernels
// ============================================================================
//
// In a CPML region the raw finite difference D is replaced by
//     D_cpml = D / kappa + psi
//     psi_new = b * psi_old + c * D
// Because the Stage 1 passes already applied the raw D, a face dispatch adds
// the per-axis difference
//     delta = (1/kappa - 1) * D + psi_new
// to the field update. Each face writes only two field components, so edge and
// corner cells accumulate exact additive corrections from every active axis.
//
// Face slabs:
//   x: linear = t + N * (y + ny * z)          size_x = N * ny * nz
//   y: linear = x + nx * (t + N * z)          size_y = N * nx * nz
//   z: linear = x + nx * (y + ny * t)         size_z = N * nx * ny
// with t = 0 outermost near the PEC backing and t = N-1 innermost. H slabs use
// field coordinates 0..N-1 (low) or extent-N..extent-1 (high) and magnetic
// LUTs h_*. E slabs use coordinates 1..N (low, skipping the clamped PEC plane
// 0) or extent-N..extent-1 (high) and electric LUTs e_*.

struct CpmlCorrection {
    psi_new: f32,
    delta: f32,
};

fn cpml_correction(psi_old: f32, deriv: f32, coef: vec4<f32>) -> CpmlCorrection {
    let psi_new = coef.y * psi_old + coef.z * deriv;
    let delta = (coef.x - 1.0) * deriv + psi_new;
    return CpmlCorrection(psi_new, delta);
}

// ---- H boundary slabs: x faces ---------------------------------------------
//   term 0: Hy <- +ch * delta(D_x^+ Ez)
//   term 1: Hz <- -ch * delta(D_x^+ Ey)
fn update_h_face_x(linear: u32, high: bool) {
    let n = params.cpml_cells;
    let ny = params.ny;
    let nz = params.nz;
    let total = n * ny * nz;
    if (linear >= total) {
        return;
    }

    let t = linear % n;
    let rem = linear / n;
    let y = rem % ny;
    let z = rem / ny;
    let x = select(t, params.nx - 1u - t, high);

    let sx = params.sx;
    let sxy = sx * params.sy;
    let i = padded_index(x, y, z);
    let coef = cpml_coeffs.h_x[t];

    let slab = total;
    let base = select(0u, 4u * slab, high) + linear;
    let ch = params.ch;

    let d_ez = ez[i + 1u] - ez[i];
    let h_term = cpml_correction(psi[base], d_ez, coef);
    psi[base] = h_term.psi_new;
    hy[i] = hy[i] + ch * h_term.delta;

    let i1 = base + slab;
    let d_ey = ey[i + 1u] - ey[i];
    let h_term1 = cpml_correction(psi[i1], d_ey, coef);
    psi[i1] = h_term1.psi_new;
    hz[i] = hz[i] - ch * h_term1.delta;
}

// ---- H boundary slabs: y faces ---------------------------------------------
//   term 0: Hx <- -ch * delta(D_y^+ Ez)
//   term 1: Hz <- +ch * delta(D_y^+ Ex)
fn update_h_face_y(linear: u32, high: bool) {
    let n = params.cpml_cells;
    let nx = params.nx;
    let nz = params.nz;
    let total = n * nx * nz;
    if (linear >= total) {
        return;
    }

    let x = linear % nx;
    let rem = linear / nx;
    let t = rem % n;
    let z = rem / n;
    let y = select(t, params.ny - 1u - t, high);

    let sx = params.sx;
    let i = padded_index(x, y, z);
    let coef = cpml_coeffs.h_y[t];

    let slab_x = n * params.ny * nz;
    let slab = total;
    let base = 8u * slab_x + select(0u, 4u * slab, high) + linear;
    let ch = params.ch;

    let d_ez = ez[i + sx] - ez[i];
    let h_term = cpml_correction(psi[base], d_ez, coef);
    psi[base] = h_term.psi_new;
    hx[i] = hx[i] - ch * h_term.delta;

    let i1 = base + slab;
    let d_ex = ex[i + sx] - ex[i];
    let h_term1 = cpml_correction(psi[i1], d_ex, coef);
    psi[i1] = h_term1.psi_new;
    hz[i] = hz[i] + ch * h_term1.delta;
}

// ---- H boundary slabs: z faces ---------------------------------------------
//   term 0: Hx <- +ch * delta(D_z^+ Ey)
//   term 1: Hy <- -ch * delta(D_z^+ Ex)
fn update_h_face_z(linear: u32, high: bool) {
    let n = params.cpml_cells;
    let nx = params.nx;
    let ny = params.ny;
    let total = n * nx * ny;
    if (linear >= total) {
        return;
    }

    let x = linear % nx;
    let rem = linear / nx;
    let y = rem % ny;
    let t = rem / ny;
    let z = select(t, params.nz - 1u - t, high);

    let sx = params.sx;
    let sxy = sx * params.sy;
    let i = padded_index(x, y, z);
    let coef = cpml_coeffs.h_z[t];

    let slab_x = n * ny * params.nz;
    let slab_y = n * nx * params.nz;
    let slab = total;
    let base = 8u * slab_x + 8u * slab_y + select(0u, 4u * slab, high) + linear;
    let ch = params.ch;

    let d_ey = ey[i + sxy] - ey[i];
    let h_term = cpml_correction(psi[base], d_ey, coef);
    psi[base] = h_term.psi_new;
    hx[i] = hx[i] + ch * h_term.delta;

    let i1 = base + slab;
    let d_ex = ex[i + sxy] - ex[i];
    let h_term1 = cpml_correction(psi[i1], d_ex, coef);
    psi[i1] = h_term1.psi_new;
    hy[i] = hy[i] - ch * h_term1.delta;
}

// ---- E boundary slabs: x faces ---------------------------------------------
// Low slab coordinates: x = 1 + t; high slab coordinates: x = nx - 1 - t.
//   term 2: Ey <- -ce * delta(D_x^- Hz)   (clamped on z=0 plane)
//   term 3: Ez <- +ce * delta(D_x^- Hy)   (clamped on y=0 plane)
fn update_e_face_x(linear: u32, high: bool) {
    let n = params.cpml_cells;
    let ny = params.ny;
    let nz = params.nz;
    let total = n * ny * nz;
    if (linear >= total) {
        return;
    }

    let t = linear % n;
    let rem = linear / n;
    let y = rem % ny;
    let z = rem / ny;
    let x = select(1u + t, params.nx - 1u - t, high);

    let linear_cell = x + params.nx * (y + params.ny * z);
    let mat = unpack_material(linear_cell);
    if (mat == MAT_PEC) {
        return;
    }
    let ce = params.ce_base / relative_permittivity(mat);

    let i = padded_index(x, y, z);
    let coef = cpml_coeffs.e_x[t];
    let slab = total;
    let base = select(0u, 4u * slab, high) + linear;

    let i2 = base + 2u * slab;
    if (z != 0u) {
        let d_hz = hz[i] - hz[i - 1u];
        let e_term = cpml_correction(psi[i2], d_hz, coef);
        psi[i2] = e_term.psi_new;
        ey[i] = ey[i] - ce * e_term.delta;
    }

    let i3 = base + 3u * slab;
    if (y != 0u) {
        let d_hy = hy[i] - hy[i - 1u];
        let e_term3 = cpml_correction(psi[i3], d_hy, coef);
        psi[i3] = e_term3.psi_new;
        ez[i] = ez[i] + ce * e_term3.delta;
    }
}

// ---- E boundary slabs: y faces ---------------------------------------------
// Low slab coordinates: y = 1 + t; high slab coordinates: y = ny - 1 - t.
//   term 2: Ex <- +ce * delta(D_y^- Hz)   (clamped on z=0 plane)
//   term 3: Ez <- -ce * delta(D_y^- Hx)   (clamped on x=0 plane)
fn update_e_face_y(linear: u32, high: bool) {
    let n = params.cpml_cells;
    let nx = params.nx;
    let nz = params.nz;
    let total = n * nx * nz;
    if (linear >= total) {
        return;
    }

    let x = linear % nx;
    let rem = linear / nx;
    let t = rem % n;
    let z = rem / n;
    let y = select(1u + t, params.ny - 1u - t, high);

    let linear_cell = x + params.nx * (y + params.ny * z);
    let mat = unpack_material(linear_cell);
    if (mat == MAT_PEC) {
        return;
    }
    let ce = params.ce_base / relative_permittivity(mat);

    let sx = params.sx;
    let i = padded_index(x, y, z);
    let coef = cpml_coeffs.e_y[t];
    let slab_x = n * params.ny * nz;
    let slab = total;
    let base = 8u * slab_x + select(0u, 4u * slab, high) + linear;

    let i2 = base + 2u * slab;
    if (z != 0u) {
        let d_hz = hz[i] - hz[i - sx];
        let e_term = cpml_correction(psi[i2], d_hz, coef);
        psi[i2] = e_term.psi_new;
        ex[i] = ex[i] + ce * e_term.delta;
    }

    let i3 = base + 3u * slab;
    if (x != 0u) {
        let d_hx = hx[i] - hx[i - sx];
        let e_term3 = cpml_correction(psi[i3], d_hx, coef);
        psi[i3] = e_term3.psi_new;
        ez[i] = ez[i] - ce * e_term3.delta;
    }
}

// ---- E boundary slabs: z faces ---------------------------------------------
// Low slab coordinates: z = 1 + t; high slab coordinates: z = nz - 1 - t.
//   term 2: Ex <- -ce * delta(D_z^- Hy)   (clamped on y=0 plane)
//   term 3: Ey <- +ce * delta(D_z^- Hx)   (clamped on x=0 plane)
fn update_e_face_z(linear: u32, high: bool) {
    let n = params.cpml_cells;
    let nx = params.nx;
    let ny = params.ny;
    let total = n * nx * ny;
    if (linear >= total) {
        return;
    }

    let x = linear % nx;
    let rem = linear / nx;
    let y = rem % ny;
    let t = rem / ny;
    let z = select(1u + t, params.nz - 1u - t, high);

    let linear_cell = x + params.nx * (y + params.ny * z);
    let mat = unpack_material(linear_cell);
    if (mat == MAT_PEC) {
        return;
    }
    let ce = params.ce_base / relative_permittivity(mat);

    let sx = params.sx;
    let sxy = sx * params.sy;
    let i = padded_index(x, y, z);
    let coef = cpml_coeffs.e_z[t];
    let slab_x = n * ny * params.nz;
    let slab_y = n * nx * params.nz;
    let slab = total;
    let base = 8u * slab_x + 8u * slab_y + select(0u, 4u * slab, high) + linear;

    let i2 = base + 2u * slab;
    if (y != 0u) {
        let d_hy = hy[i] - hy[i - sxy];
        let e_term = cpml_correction(psi[i2], d_hy, coef);
        psi[i2] = e_term.psi_new;
        ex[i] = ex[i] - ce * e_term.delta;
    }

    let i3 = base + 3u * slab;
    if (x != 0u) {
        let d_hx = hx[i] - hx[i - sxy];
        let e_term3 = cpml_correction(psi[i3], d_hx, coef);
        psi[i3] = e_term3.psi_new;
        ey[i] = ey[i] + ce * e_term3.delta;
    }
}

// ---- 12 flattened boundary-slab entry points (6 faces x H/E) ---------------

@compute @workgroup_size(256)
fn update_h_face_x_lo(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_h_face_x(gid.x, false);
}

@compute @workgroup_size(256)
fn update_h_face_x_hi(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_h_face_x(gid.x, true);
}

@compute @workgroup_size(256)
fn update_h_face_y_lo(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_h_face_y(gid.x, false);
}

@compute @workgroup_size(256)
fn update_h_face_y_hi(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_h_face_y(gid.x, true);
}

@compute @workgroup_size(256)
fn update_h_face_z_lo(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_h_face_z(gid.x, false);
}

@compute @workgroup_size(256)
fn update_h_face_z_hi(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_h_face_z(gid.x, true);
}

@compute @workgroup_size(256)
fn update_e_face_x_lo(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_e_face_x(gid.x, false);
}

@compute @workgroup_size(256)
fn update_e_face_x_hi(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_e_face_x(gid.x, true);
}

@compute @workgroup_size(256)
fn update_e_face_y_lo(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_e_face_y(gid.x, false);
}

@compute @workgroup_size(256)
fn update_e_face_y_hi(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_e_face_y(gid.x, true);
}

@compute @workgroup_size(256)
fn update_e_face_z_lo(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_e_face_z(gid.x, false);
}

@compute @workgroup_size(256)
fn update_e_face_z_hi(@builtin(global_invocation_id) gid: vec3<u32>) {
    update_e_face_z(gid.x, true);
}
