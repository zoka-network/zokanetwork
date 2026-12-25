use super::*;
use p3_field::{
    coset::TwoAdicMultiplicativeCoset, BasedVectorSpace, ExtensionField, Field, TwoAdicField,
};
use p3_security::{
    fri::FriRegime,
    shape::{InstanceShape, StarkAirParams},
    stark::proven_security_report,
    RegimeReport,
};
use p3_uni_stark::{AirLayout, ConjecturedSecurity, OpeningShape, ProvenSecurity, StarkSecurityParams};

fn shapes() -> Vec<(usize, usize)> {
    TRANSFER_INPUTS
        .into_iter()
        .map(|n| (n, TRANSFER_OUTPUTS))
        .collect()
}

#[test]
fn the_degree_16_extension_is_a_field_with_its_two_adic_generators() {
    let x = Challenge16::from_basis_coefficients_fn(|i| if i == 1 { F::ONE } else { F::ZERO });
    assert_eq!(x.exp_u64(16), Challenge16::from(F::from_u32(3)));
    // Some elements with every coefficient set: inverses and associativity.
    let a = Challenge16::from_basis_coefficients_fn(|i| F::from_u32(7 + 13 * i as u32));
    let b = Challenge16::from_basis_coefficients_fn(|i| F::from_u32(1_000_003 * (i as u32 + 1)));
    let c = Challenge16::from_basis_coefficients_fn(|i| F::from_u32(i as u32 * i as u32 + 5));
    assert_eq!(a * a.inverse(), Challenge16::ONE);
    assert_eq!(b * b.inverse(), Challenge16::ONE);
    assert_eq!((a * b) * c, a * (b * c));
    assert_eq!(a * (b + c), a * b + a * c);
    assert_eq!(a.square(), a * a);
    // Every two-adic generator has its exact order and squares into the
    // previous one, down into the base field's.
    for bits in 1..=28 {
        let g = Challenge16::two_adic_generator(bits);
        assert_eq!(g.exp_power_of_2(bits), Challenge16::ONE, "{bits}");
        assert_ne!(g.exp_power_of_2(bits - 1), Challenge16::ONE, "{bits}");
        assert_eq!(g.square(), Challenge16::two_adic_generator(bits - 1), "{bits}");
    }
    // The same element, read through Frobenius: a^p is a conjugate, a^(p^16) = a.
    let p = 0x7f00_0001u64;
    let mut frob = a;
    for _ in 0..16 {
        frob = frob.exp_u64(p);
    }
    assert_eq!(frob, a);
    assert_ne!(a.exp_u64(p), a, "a has coefficients outside the base field");
}

#[test]
fn a_v6_proof_verifies_and_is_no_proof_of_version_5() {
    let (s, w) = sample(2, 2);
    let v6 = prove(&s, &w).unwrap();
    assert_eq!(v6.version, PROOF_VERSION);
    verify(&s, &v6).unwrap();
    // No network accepts version 6.
    for network in 0..=4 {
        assert!(!proof_fits_network(PROOF_VERSION, network));
    }
    assert!(verify_transfer(&s, &v6).is_err());
    // The same bytes under version 5, and version 5's under version 6.
    let v5 = prove_v5(&s, &w).unwrap();
    verify_v5(&s, &v5).unwrap();
    let mut as_v5 = v6.clone();
    as_v5.version = PROOF_V5;
    assert!(verify_v5(&s, &as_v5).is_err());
    let mut as_v6 = v5.clone();
    as_v6.version = PROOF_VERSION;
    assert!(verify(&s, &as_v6).is_err());
    // Another statement: another fee.
    let mut other = s.clone();
    other.fee += 1;
    assert!(verify(&other, &v6).is_err());
    // One flipped byte anywhere in the middle.
    let mut bent = v6.clone();
    let at = bent.proof.len() / 2;
    bent.proof[at] ^= 1;
    assert!(verify(&s, &bent).is_err());
    eprintln!(
        "2x2 proof: {} bytes in version 5, {} in v6",
        v5.proof.len(),
        v6.proof.len()
    );
}

#[test]
fn every_candidate_fits_its_hiding_budget() {
    for params in CANDIDATES {
        assert!(params.fits(), "{}", params.name);
    }
    // 512 rows: at most 224 queries with 16 random codewords.
    let at = |queries| Params {
        name: "",
        log_blowup: 3,
        queries,
        query_pow: 0,
        min_rows: 512,
    };
    assert!(at(224).fits() && !at(225).fits());
}

/// What the estimator of Plonky3 reports for `air` under `params`, with the
/// challenge field `EF` and a hash of `collision` bits of collision
/// resistance: the best proven regime and the conjectured one.
struct Estimate {
    unique: f64,
    list: f64,
    conjectured: f64,
    unique_report: RegimeReport,
    list_report: Option<RegimeReport>,
}
impl Estimate {
    fn proven(&self) -> f64 {
        self.unique.max(self.list)
    }
}

fn estimate<EF: ExtensionField<F>>(
    air: &NarrowAir,
    log_blowup: usize,
    queries: usize,
    query_pow: usize,
    challenge_bits: usize,
    collision: usize,
    codewords: usize,
) -> Estimate {
    let fri = FriParameters::<()> {
        log_blowup,
        log_final_poly_len: 0,
        max_log_arity: 1,
        num_queries: queries,
        batch_proof_of_work_bits: 0,
        commit_proof_of_work_bits: 0,
        query_proof_of_work_bits: query_pow,
        mmcs: (),
    };
    let degree_bits = air.layout.rows.ilog2() as usize + 1;
    let params = StarkSecurityParams::from_air::<F, EF, _>(
        fri.security_regime(),
        air,
        AirLayout::from_air::<F>(air),
        TwoAdicMultiplicativeCoset::new(F::ONE, air.layout.rows.ilog2() as usize).unwrap(),
        challenge_bits,
        collision,
        2,
        OpeningShape::hiding(codewords),
        fri.grinding_sites(),
    );
    let reference = ProvenSecurity::compute_from_proof(degree_bits, &params);
    let regime = FriRegime {
        log_blowup: params.fri_log_blowup,
        num_queries: params.fri_num_queries,
        log_final_poly_len: params.fri_log_final_poly_len,
        max_log_arity: params.fri_max_log_arity,
        commit_pow_bits: params.fri_commit_proof_of_work_bits,
        query_pow_bits: params.fri_query_proof_of_work_bits,
    };
    let air_params = StarkAirParams {
        num_constraints: params.num_constraints,
        max_constraint_degree: params.air_max_constraint_degree,
        num_quotient_chunks: params.num_quotient_chunks,
        max_combo: params.max_combo,
    };
    let shape = InstanceShape {
        log_trace_length: degree_bits,
        modulus_bits: params.num_modulus_bits,
        collision_resistance: params.collision_resistance,
        num_batched_functions: params.num_batched_functions,
    };
    let report = proven_security_report(&regime, &air_params, &shape, &[], &params.grinding);
    // The same numbers Plonky3 itself reports.
    assert_eq!(report.udr.security_bits() as usize, reference.unique_decoding_bits);
    assert_eq!(
        report.ldr.as_ref().map_or(0, |r| r.security_bits() as usize),
        reference.list_decoding_bits
    );
    Estimate {
        unique: report.udr.security_bits(),
        list: report.ldr.as_ref().map_or(0.0, RegimeReport::security_bits),
        conjectured: ConjecturedSecurity::compute_from_params(&params, degree_bits).security_bits
            as f64,
        unique_report: report.udr,
        list_report: report.ldr,
    }
}

fn terms(report: &RegimeReport) -> String {
    report
        .terms()
        .iter()
        .map(|term| format!("{} {:.1}", term.label, term.bits.bits()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// "Without the cap": a hash hypothesis no term reaches.
const NO_CAP: usize = 2048;

/// The orientative quantum reading of `docs/MARGEN-DE-SOLIDEZ.md`: about
/// half the protocol's classical bits (the `t²·ε` of Chiesa, Manohar and
/// Spooner, TCC 2019), and at most a third of the digest (their `t³/2^λ`).
/// No constants: an orientation, not a measurement.
fn quantum_reading(protocol: f64, digest_bits: usize) -> f64 {
    (protocol / 2.0).min(digest_bits as f64 / 3.0)
}

#[test]
fn the_estimate_of_every_candidate_and_shape() {
    eprintln!("\n| configuration | shape | rows | classical, cap 128 | cap 256 | without the cap | conjectured | quantum reading (256-bit / 512-bit digest) |");
    eprintln!("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |");
    let mut v5_weakest = f64::MAX;
    for (n, m) in shapes() {
        let air = NarrowAir::keyed(n, m);
        let capped = estimate::<Challenge>(&air, LOG_BLOWUP, QUERIES, 0, 247, 128, RANDOM_CODEWORDS);
        let free = estimate::<Challenge>(&air, LOG_BLOWUP, QUERIES, 0, 247, NO_CAP, RANDOM_CODEWORDS);
        v5_weakest = v5_weakest.min(free.proven());
        eprintln!(
            "| v5 (degree 8, Keccak-256, blowup 8, 160 queries) | {n}x{m} | {} | {:.1} | - | {:.1} | {:.1} | {:.1} |",
            air.layout.rows,
            capped.proven(),
            free.proven(),
            free.conjectured,
            quantum_reading(free.proven(), 256)
        );
    }
    let mut weakest_of = Vec::new();
    for params in CANDIDATES {
        let mut weakest = f64::MAX;
        for (n, m) in shapes() {
            let air = air(n, m, params);
            let est = |collision| {
                estimate::<Challenge16>(
                    &air,
                    params.log_blowup,
                    params.queries,
                    params.query_pow,
                    CHALLENGE_BITS,
                    collision,
                    RANDOM_CODEWORDS_V6,
                )
            };
            let (c128, c256, free) = (est(128), est(256), est(NO_CAP));
            weakest = weakest.min(free.proven());
            eprintln!(
                "| v6: {} | {n}x{m} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} / {:.1} |",
                params.name,
                air.layout.rows,
                c128.proven(),
                c256.proven(),
                free.proven(),
                free.conjectured,
                quantum_reading(free.proven(), 256),
                quantum_reading(free.proven(), 512)
            );
        }
        weakest_of.push((params.name, weakest));
    }
    eprintln!("\nweakest shape, without the cap: v5 {v5_weakest:.1}");
    for (name, weakest) in &weakest_of {
        eprintln!("weakest shape, without the cap: {name} {weakest:.1}");
    }
    // The terms, for the weakest shape of v5 and of the recommended v6.
    for (n, m) in [(2, 2), (8, 2)] {
        let v5 = estimate::<Challenge>(&NarrowAir::keyed(n, m), LOG_BLOWUP, QUERIES, 0, 247, NO_CAP, RANDOM_CODEWORDS);
        let v6 = estimate::<Challenge16>(&air(n, m, V6), V6.log_blowup, V6.queries, V6.query_pow, CHALLENGE_BITS, NO_CAP, RANDOM_CODEWORDS_V6);
        for (name, e) in [("v5", &v5), ("v6", &v6)] {
            eprintln!("{name} {n}x{m} unique decoding: {}", terms(&e.unique_report));
            if let Some(list) = &e.list_report {
                eprintln!("{name} {n}x{m} list decoding: {}", terms(list));
            }
        }
    }
    // What the recommendation rests on: the protocol of v6 reaches about 256
    // classical bits in every shape, twice the 128 a quantum reading needs.
    let v6 = weakest_of.iter().find(|(name, _)| *name == V6.name).unwrap().1;
    assert!(v6 > v5_weakest, "v6 {v6} against v5 {v5_weakest}");
}

/// What each version costs, per shape: proof bytes, time to prove and to
/// verify. Slow: run it by name, in release, on an idle machine.
#[test]
#[ignore = "proves a payment per shape and version; run with --ignored"]
fn what_v6_costs() {
    eprintln!("\n| shape | proof | bytes | prove | verify |");
    eprintln!("| --- | --- | ---: | ---: | ---: |");
    for inputs in TRANSFER_INPUTS {
        let (s, w) = sample(inputs.min(3), inputs);
        let started = std::time::Instant::now();
        let v5 = prove_v5(&s, &w).unwrap();
        let proving = started.elapsed();
        let started = std::time::Instant::now();
        verify_v5(&s, &v5).unwrap();
        let verifying = started.elapsed();
        eprintln!(
            "| {inputs}x{TRANSFER_OUTPUTS} | v5 | {} | {:.2} s | {:.0} ms |",
            v5.proof.len(),
            proving.as_secs_f64(),
            verifying.as_secs_f64() * 1000.0
        );
        for params in CANDIDATES {
            if inputs != 2 && params.name != V6.name {
                continue;
            }
            let started = std::time::Instant::now();
            let v6 = prove_with(&s, &w, params).unwrap();
            let proving = started.elapsed();
            let started = std::time::Instant::now();
            verify_with(&s, &v6, params).unwrap();
            let verifying = started.elapsed();
            eprintln!(
                "| {inputs}x{TRANSFER_OUTPUTS} | v6: {} | {} | {:.2} s | {:.0} ms |",
                params.name,
                v6.proof.len(),
                proving.as_secs_f64(),
                verifying.as_secs_f64() * 1000.0
            );
        }
    }
}
