//! Touchstone v1.1 `.s1p` / `.s2p` writer for CopperWave S-parameter results.
//!
//! Files use ascending frequency rows, the standard two-port column order
//! `S11 S21 S12 S22`, a `# GHz S <RI|MA|DB> R <Z0>` option line, and `!`
//! comment headers carrying solver/board metadata. The writer rejects port
//! counts other than 1 or 2 and any non-finite frequency or S value.

use copperwave_core::{Complex64, SParameterResult};

/// Output data format for Touchstone v1.1 files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchstoneFormat {
    /// Real/imaginary pairs (`RI`).
    Ri,
    /// Magnitude in dB and angle in degrees (`DB`).
    Db,
    /// Linear magnitude and angle in degrees (`MA`).
    Ma,
}

impl TouchstoneFormat {
    /// Touchstone option-line token.
    pub const fn token(self) -> &'static str {
        match self {
            Self::Ri => "RI",
            Self::Db => "DB",
            Self::Ma => "MA",
        }
    }

    /// Parses a CLI/Touchstone format token.
    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_uppercase().as_str() {
            "RI" => Ok(Self::Ri),
            "DB" => Ok(Self::Db),
            "MA" => Ok(Self::Ma),
            other => Err(format!(
                "unsupported Touchstone format '{other}' (expected RI, DB or MA)"
            )),
        }
    }

    fn encode(self, value: Complex64) -> (f64, f64) {
        match self {
            Self::Ri => (value.re, value.im),
            Self::Db => (
                if value.norm() > 0.0 {
                    20.0 * value.norm().log10()
                } else {
                    -999.0
                },
                value.arg().to_degrees(),
            ),
            Self::Ma => (value.norm(), value.arg().to_degrees()),
        }
    }
}

/// Formats a 1-port or 2-port [`SParameterResult`] as Touchstone v1.1 text.
///
/// `comments` are written as `!` header lines (a leading `!` is added when
/// missing). `reference_ohm` must match the port reference impedance and is
/// written in the option line.
pub fn format_touchstone(
    result: &SParameterResult,
    comments: &[String],
    format: TouchstoneFormat,
    reference_ohm: f64,
) -> Result<String, String> {
    let ports = result.port_count;
    if ports != 1 && ports != 2 {
        return Err(format!(
            "Touchstone export supports 1-port (.s1p) and 2-port (.s2p) results, got {ports} ports"
        ));
    }
    if !reference_ohm.is_finite() || reference_ohm <= 0.0 {
        return Err(format!(
            "Touchstone reference impedance must be finite and positive, got {reference_ohm}"
        ));
    }
    for port in &result.ports {
        if (port.resistance_ohm - reference_ohm).abs() > 1.0e-6 * reference_ohm.max(1.0) {
            return Err(format!(
                "port {} reference impedance {} ohm differs from requested {} ohm",
                port.index, port.resistance_ohm, reference_ohm
            ));
        }
    }
    let mut output = String::new();
    for comment in comments {
        let trimmed = comment.trim_end();
        if trimmed.is_empty() {
            output.push_str("!\n");
        } else if trimmed.starts_with('!') {
            output.push_str(trimmed);
            output.push('\n');
        } else {
            output.push_str("! ");
            output.push_str(trimmed);
            output.push('\n');
        }
    }
    output.push_str(&format!(
        "# GHz S {} R {:.6}\n",
        format.token(),
        reference_ohm
    ));

    let mut previous: Option<f64> = None;
    for freq_index in 0..result.frequencies_ghz.len() {
        let frequency = result.frequencies_ghz[freq_index];
        if !frequency.is_finite() || frequency < 0.0 {
            return Err(format!(
                "non-finite or negative frequency at row {freq_index}: {frequency}"
            ));
        }
        if let Some(prev) = previous {
            if frequency <= prev {
                return Err(format!(
                    "Touchstone frequencies must be strictly ascending: {prev} GHz then {frequency} GHz"
                ));
            }
        }
        previous = Some(frequency);

        let row_values: Vec<Complex64> = if ports == 1 {
            vec![result.s_at(freq_index, 0, 0)]
        } else {
            // Touchstone v1.1 two-port ordering: S11 S21 S12 S22.
            vec![
                result.s_at(freq_index, 0, 0),
                result.s_at(freq_index, 1, 0),
                result.s_at(freq_index, 0, 1),
                result.s_at(freq_index, 1, 1),
            ]
        };
        output.push_str(&format!("{frequency:.9}"));
        for value in row_values {
            if !value.re.is_finite() || !value.im.is_finite() {
                return Err(format!(
                    "non-finite S value at frequency row {freq_index} ({frequency} GHz)"
                ));
            }
            let (first, second) = format.encode(value);
            output.push_str(&format!(" {first:.9e} {second:.9e}"));
        }
        output.push('\n');
    }
    Ok(output)
}

/// Parsed Touchstone file used for round-trip verification and tests.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedTouchstone {
    pub port_count: usize,
    pub reference_ohm: f64,
    pub format: TouchstoneFormat,
    pub frequencies_ghz: Vec<f64>,
    /// `s[freq_index][out_port][in_port]`.
    pub s: Vec<Vec<Vec<Complex64>>>,
}

#[cfg(test)]
pub fn parse_touchstone(text: &str) -> Result<ParsedTouchstone, String> {
    let mut unit_scale_ghz = 1.0e9;
    let mut format = TouchstoneFormat::Ri;
    let mut reference_ohm = 50.0;
    let mut data_lines: Vec<Vec<f64>> = Vec::new();
    let mut saw_option = false;

    for (line_index, raw_line) in text.lines().enumerate() {
        let line = raw_line.split('!').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            let tokens: Vec<&str> = rest.split_whitespace().collect();
            let mut index = 0;
            while index < tokens.len() {
                match tokens[index].to_ascii_uppercase().as_str() {
                    "HZ" => unit_scale_ghz = 1.0e-9,
                    "KHZ" => unit_scale_ghz = 1.0e-6,
                    "MHZ" => unit_scale_ghz = 1.0e-3,
                    "GHZ" => unit_scale_ghz = 1.0,
                    "S" => {}
                    "RI" => format = TouchstoneFormat::Ri,
                    "DB" => format = TouchstoneFormat::Db,
                    "MA" => format = TouchstoneFormat::Ma,
                    "R" => {
                        index += 1;
                        let token = tokens.get(index).ok_or_else(|| {
                            format!("missing reference impedance on line {}", line_index + 1)
                        })?;
                        reference_ohm = token.parse::<f64>().map_err(|_| {
                            format!(
                                "invalid reference impedance '{token}' on line {}",
                                line_index + 1
                            )
                        })?;
                    }
                    other => {
                        return Err(format!(
                            "unsupported Touchstone option '{other}' on line {}",
                            line_index + 1
                        ));
                    }
                }
                index += 1;
            }
            saw_option = true;
            continue;
        }
        let mut line_numbers = Vec::new();
        for token in line.split_whitespace() {
            let value = token.parse::<f64>().map_err(|_| {
                format!("invalid numeric token '{token}' on line {}", line_index + 1)
            })?;
            line_numbers.push(value);
        }
        data_lines.push(line_numbers);
    }
    if !saw_option {
        return Err("missing Touchstone option line starting with '#'".to_owned());
    }
    if data_lines.is_empty() {
        return Err("Touchstone file contains no data rows".to_owned());
    }
    let first_len = data_lines[0].len();
    let port_count = match first_len {
        3 => 1usize,
        9 => 2usize,
        other => {
            return Err(format!(
                "unsupported Touchstone row length {other} (only 3-token 1-port and 9-token 2-port rows are supported)"
            ));
        }
    };
    let expected_len = 1 + 2 * port_count * port_count;
    let mut frequencies_ghz = Vec::with_capacity(data_lines.len());
    let mut s = Vec::with_capacity(data_lines.len());
    for (row_index, line_numbers) in data_lines.into_iter().enumerate() {
        if line_numbers.len() != expected_len {
            return Err(format!(
                "Touchstone data row {} has {} tokens, expected {expected_len}",
                row_index + 1,
                line_numbers.len()
            ));
        }
        frequencies_ghz.push(line_numbers[0] * unit_scale_ghz);
        let mut row = Vec::with_capacity(port_count * port_count);
        for pair in 0..port_count * port_count {
            let first = line_numbers[1 + pair * 2];
            let second = line_numbers[2 + pair * 2];
            row.push(decode_value(format, first, second));
        }
        if port_count == 1 {
            s.push(vec![vec![row[0]]]);
        } else {
            // Stored order S11 S21 S12 S22 -> matrix [out][in].
            s.push(vec![vec![row[0], row[2]], vec![row[1], row[3]]]);
        }
    }
    Ok(ParsedTouchstone {
        port_count,
        reference_ohm,
        format,
        frequencies_ghz,
        s,
    })
}

#[cfg(test)]
fn decode_value(format: TouchstoneFormat, first: f64, second: f64) -> Complex64 {
    match format {
        TouchstoneFormat::Ri => Complex64::new(first, second),
        TouchstoneFormat::Db => {
            let magnitude = 10.0_f64.powf(first / 20.0);
            Complex64::from_polar(magnitude, second.to_radians())
        }
        TouchstoneFormat::Ma => Complex64::from_polar(first, second.to_radians()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use copperwave_core::{
        ExcitationRun, PortOrientation, PortSeries, SParameterConfig, SParameterResult,
        extract_sparameters,
    };

    fn analytic_result(matrix: [[Complex64; 2]; 2], z0: f64) -> SParameterResult {
        let dt = 25.0e-12;
        let samples = 400usize;
        let frequency_hz = 1.0e9;
        let omega = std::f64::consts::TAU * frequency_hz * dt;
        let cells = [[10, 12, 12], [20, 12, 12]];
        let orientations = [PortOrientation::XPos, PortOrientation::XNeg];
        let make_run = |excited_port: usize| {
            let series = (0..2)
                .map(|port| {
                    let mut voltage = Vec::with_capacity(samples);
                    let mut current = Vec::with_capacity(samples);
                    for n in 0..samples {
                        let (sin, cos) = (omega * n as f64).sin_cos();
                        let incident = Complex64::new(cos, sin);
                        let a_out = if port == excited_port {
                            incident
                        } else {
                            Complex64::new(0.0, 0.0)
                        };
                        let b_out = matrix[port][excited_port] * incident;
                        let v = (a_out + b_out) * z0.sqrt();
                        let i = (a_out - b_out) / z0.sqrt();
                        voltage.push(v.re as f32);
                        current.push(i.re as f32);
                    }
                    PortSeries {
                        port,
                        cell: cells[port],
                        orientation: orientations[port],
                        resistance_ohm: z0 as f32,
                        voltage,
                        current,
                    }
                })
                .collect();
            ExcitationRun {
                excited_port,
                series,
            }
        };
        let config = SParameterConfig::single_ghz(1.0).unwrap();
        extract_sparameters(&config, dt, &[make_run(0), make_run(1)]).unwrap()
    }

    fn assert_complex_near(actual: Complex64, expected: Complex64, tolerance: f64) {
        assert!(
            (actual - expected).norm() <= tolerance,
            "expected {expected}, got {actual} (|delta| = {})",
            (actual - expected).norm()
        );
    }

    #[test]
    fn round_trips_ri_db_and_ma_with_standard_two_port_order() {
        let matrix = [
            [Complex64::new(0.15, -0.08), Complex64::new(0.82, 0.21)],
            [Complex64::new(0.82, 0.21), Complex64::new(-0.11, 0.04)],
        ];
        let result = analytic_result(matrix, 50.0);
        for format in [
            TouchstoneFormat::Ri,
            TouchstoneFormat::Db,
            TouchstoneFormat::Ma,
        ] {
            let text = format_touchstone(
                &result,
                &["CopperWave unit test".to_owned(), "board=demo".to_owned()],
                format,
                50.0,
            )
            .unwrap();
            assert!(text.starts_with("! CopperWave unit test\n! board=demo\n"));
            assert!(text.contains(&format!("# GHz S {} R 50.000000", format.token())));
            let parsed = parse_touchstone(&text).unwrap();
            assert_eq!(parsed.port_count, 2);
            assert_eq!(parsed.format, format);
            assert_eq!(parsed.reference_ohm, 50.0);
            assert_eq!(parsed.frequencies_ghz, vec![1.0]);
            let tolerance = if format == TouchstoneFormat::Ri {
                1.0e-6
            } else {
                2.0e-4
            };
            assert_complex_near(parsed.s[0][0][0], matrix[0][0], tolerance);
            assert_complex_near(parsed.s[0][1][0], matrix[1][0], tolerance);
            assert_complex_near(parsed.s[0][0][1], matrix[0][1], tolerance);
            assert_complex_near(parsed.s[0][1][1], matrix[1][1], tolerance);
        }
    }

    #[test]
    fn two_port_column_order_is_s11_s21_s12_s22() {
        let matrix = [
            [Complex64::new(0.1, 0.0), Complex64::new(0.5, 0.0)],
            [Complex64::new(0.25, 0.0), Complex64::new(0.2, 0.0)],
        ];
        let result = analytic_result(matrix, 50.0);
        let text = format_touchstone(&result, &[], TouchstoneFormat::Ri, 50.0).unwrap();
        let data_line = text
            .lines()
            .find(|line| !line.starts_with('!') && !line.starts_with('#'))
            .unwrap();
        let tokens: Vec<&str> = data_line.split_whitespace().collect();
        assert_eq!(tokens.len(), 9);
        // S11, S21, S12, S22 columns.
        assert!((tokens[1].parse::<f64>().unwrap() - 0.1).abs() < 1.0e-4);
        assert!((tokens[3].parse::<f64>().unwrap() - 0.25).abs() < 1.0e-4);
        assert!((tokens[5].parse::<f64>().unwrap() - 0.5).abs() < 1.0e-4);
        assert!((tokens[7].parse::<f64>().unwrap() - 0.2).abs() < 1.0e-4);
    }

    #[test]
    fn rejects_non_finite_power_ref_mismatch_and_unsupported_port_counts() {
        let matrix = [
            [Complex64::new(0.0, 0.0), Complex64::new(0.5, 0.0)],
            [Complex64::new(0.5, 0.0), Complex64::new(0.0, 0.0)],
        ];
        let result = analytic_result(matrix, 50.0);
        assert!(format_touchstone(&result, &[], TouchstoneFormat::Ri, 75.0).is_err());
        assert!(format_touchstone(&result, &[], TouchstoneFormat::Ri, 0.0).is_err());

        // 3-port Touchstone is intentionally rejected by this 1/2-port exporter.
        let dt = 25.0e-12;
        let samples = 400usize;
        let frequency_hz = 1.0e9;
        let omega = std::f64::consts::TAU * frequency_hz * dt;
        let make_run = |excited_port: usize| {
            let series = (0..3)
                .map(|port| {
                    let mut voltage = Vec::with_capacity(samples);
                    let mut current = Vec::with_capacity(samples);
                    for n in 0..samples {
                        let (sin, cos) = (omega * n as f64).sin_cos();
                        let incident = Complex64::new(cos, sin);
                        let a_out = if port == excited_port {
                            incident
                        } else {
                            Complex64::new(0.0, 0.0)
                        };
                        let b_out = if port == excited_port {
                            incident * 0.1
                        } else {
                            Complex64::new(0.0, 0.0)
                        };
                        let v = (a_out + b_out) * 50.0_f64.sqrt();
                        let i = (a_out - b_out) / 50.0_f64.sqrt();
                        voltage.push(v.re as f32);
                        current.push(i.re as f32);
                    }
                    PortSeries {
                        port,
                        cell: [10 + 5 * port as u32, 12, 12],
                        orientation: PortOrientation::ZPos,
                        resistance_ohm: 50.0,
                        voltage,
                        current,
                    }
                })
                .collect();
            ExcitationRun {
                excited_port,
                series,
            }
        };
        let config = SParameterConfig::single_ghz(1.0).unwrap();
        let three =
            extract_sparameters(&config, dt, &[make_run(2), make_run(1), make_run(0)]).unwrap();
        assert_eq!(three.port_count, 3);
        assert!(
            format_touchstone(&three, &[], TouchstoneFormat::Ri, 50.0)
                .unwrap_err()
                .contains("1-port (.s1p) and 2-port (.s2p)")
        );
    }

    #[test]
    fn parses_single_port_with_frequency_units() {
        let text = "! s1p\n# MHz S RI R 50\n100 0.5 -0.25\n200 0.25 0.1\n";
        let parsed = parse_touchstone(text).unwrap();
        assert_eq!(parsed.port_count, 1);
        assert_eq!(parsed.frequencies_ghz, vec![0.1, 0.2]);
        assert_complex_near(parsed.s[0][0][0], Complex64::new(0.5, -0.25), 1.0e-9);
        assert_complex_near(parsed.s[1][0][0], Complex64::new(0.25, 0.1), 1.0e-9);
    }
}
