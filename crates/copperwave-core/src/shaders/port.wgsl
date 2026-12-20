// CopperWave lumped-port kernel (Stage 4, signed x/y/z gap orientation).
//
// Bindings (dedicated port bind group, set = 0):
//   0  sim_params   uniform, dynamic offset per timestep
//   1  Ex           storage read_write
//   2  Ey           storage read_write
//   3  Ez           storage read_write
//   4  Hx           storage read      (Ampere loop current)
//   5  Hy           storage read      (Ampere loop current)
//   6  Hz           storage read      (Ampere loop current)
//   7  port_table   uniform           (<= 16 PortGpu descriptors)
//   8  port_vi      storage read_write (interleaved V, I per slot and port)
//
// Orientation code in PortGpu.cell.w:
//   0 = +x, 1 = -x, 2 = +y, 3 = -y, 4 = +z, 5 = -z.
//
// Port conventions for the signed axis p = +1 (positive) or -1 (negative):
//   V = -p * E_axis * dx
//   I =  p * (curl H)_axis * dx
//   Vs = Thevenin source voltage in series with R
//   E_new = (E_base - p * (ce/R) * (Vs/dx)) / (1 + ce/R)
//
// For +z this is exactly the Stage 2 port:
//   V = -Ez*dx, I = [Hy(i,j)-Hy(i-1,j)-Hx(i,j)+Hx(i,j-1)]*dx.
// For +x/-x it spans an Ex gap (a series gap in an x-directed line); +y/-y
// spans an Ey gap. The update is implicit in R and stable for any R > 0.
// `port_vi` is indexed as (time_slot * count + port) * 2 + {V,I}.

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

struct PortGpu {
    cell: vec4<u32>,
    electrical: vec4<f32>,
};

struct PortTable {
    count: u32,
    excited_port: u32,
    reserved0: u32,
    reserved1: u32,
    ports: array<PortGpu, 16>,
};

@group(0) @binding(0) var<uniform> sim: SimParams;
@group(0) @binding(1) var<storage, read_write> ex: array<f32>;
@group(0) @binding(2) var<storage, read_write> ey: array<f32>;
@group(0) @binding(3) var<storage, read_write> ez: array<f32>;
@group(0) @binding(4) var<storage, read> hx: array<f32>;
@group(0) @binding(5) var<storage, read> hy: array<f32>;
@group(0) @binding(6) var<storage, read> hz: array<f32>;
@group(0) @binding(7) var<uniform> port_table: PortTable;
@group(0) @binding(8) var<storage, read_write> port_vi: array<f32>;

@compute @workgroup_size(32)
fn update_ports(@builtin(global_invocation_id) gid: vec3<u32>) {
    let port = gid.x;
    if (port >= port_table.count) {
        return;
    }

    let descriptor = port_table.ports[port];
    let x = descriptor.cell.x;
    let y = descriptor.cell.y;
    let z = descriptor.cell.z;
    let orientation = descriptor.cell.w;
    let axis = orientation / 2u;
    let polarity = select(1.0, -1.0, (orientation & 1u) == 1u);
    let ce = descriptor.electrical.x;
    let dx = descriptor.electrical.y;
    let resistance = descriptor.electrical.z;

    let sx = sim.sx;
    let sxy = sx * sim.sy;
    let i = (x + sim.halo_x) + sx * ((y + sim.halo_y) + sim.sy * (z + sim.halo_z));

    var source_voltage = 0.0;
    if (port == port_table.excited_port) {
        source_voltage = sim.port_source_voltage;
    }

    // Base field and the discrete (curl H) component on the same Yee edge.
    // Flips match fdtd.wgsl update_e exactly.
    var e_base = 0.0;
    var deriv = 0.0;
    if (axis == 0u) {
        e_base = ex[i];
        deriv = (hz[i] - hz[i - sx]) - (hy[i] - hy[i - sxy]);
    } else if (axis == 1u) {
        e_base = ey[i];
        deriv = (hx[i] - hx[i - sxy]) - (hz[i] - hz[i - 1u]);
    } else {
        e_base = ez[i];
        deriv = (hy[i] - hy[i - 1u]) - (hx[i] - hx[i - sx]);
    }

    // Implicit Thevenin termination:
    //   E_new = (E_base - p * (ce/R) * (Vs/dx)) / (1 + ce/R)
    let resistance_ratio = ce / resistance;
    let e_new = (e_base - polarity * resistance_ratio * (source_voltage / dx))
        / (1.0 + resistance_ratio);

    if (axis == 0u) {
        ex[i] = e_new;
    } else if (axis == 1u) {
        ey[i] = e_new;
    } else {
        ez[i] = e_new;
    }

    let current = polarity * deriv * dx;
    let voltage = -polarity * e_new * dx;

    let vi_index = (sim.time_slot * port_table.count + port) * 2u;
    port_vi[vi_index] = voltage;
    port_vi[vi_index + 1u] = current;
}
