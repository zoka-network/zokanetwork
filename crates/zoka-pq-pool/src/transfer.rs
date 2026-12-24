use crate::{
    crypto::{self, HashAir, F, RATE, ROUNDS, WIDTH, WORDS},
    model::*,
    Error,
};
use p3_air::{Air, AirBuilder, BaseAir, RowWindow, WindowAccess};
use p3_challenger::{HashChallenger, SerializingChallenger32};
use p3_commit::ExtensionMmcs;
use p3_dft::Radix2DitParallel;
use p3_field::{extension::BinomialExtensionField, Dup, PrimeCharacteristicRing};
use p3_fri::{FriParameters, HidingFriPcs};
use p3_keccak::{Keccak256Hash, KeccakF, VECTOR_LEN};
use p3_koala_bear::{default_koalabear_poseidon2_32, GenericPoseidon2LinearLayersKoalaBear};
use p3_matrix::dense::RowMajorMatrix;
use p3_merkle_tree::MerkleTreeHidingMmcs;
use p3_poseidon2_air::{generate_trace_rows, num_cols, Poseidon2Cols};
use p3_symmetric::{
    CompressionFunctionFromHasher, PaddingFreeSponge, Permutation, SerializingHasher,
};
use p3_uni_stark::{prove, verify, Proof, StarkConfig};
use rand::{rngs::StdRng, SeedableRng};
use serde::{Deserialize, Serialize};
use std::{borrow::Borrow, borrow::Cow};

type Challenge = BinomialExtensionField<F, 8>;
// What the proof commits with and draws its challenges from: Keccak, the
// permutation of SHA-3, not the Poseidon2 inside the circuit. A break of the
// young algebraic hash then forges no proof through FRI's Merkle trees or
// Fiat–Shamir, and the commitments' collision resistance is the generic 128
// bits of a 256-bit digest (docs/MARGEN-DE-SOLIDEZ.md). Plonky3 tests this very
// configuration in `p3-uni-stark/tests/fib_air.rs` (zero knowledge).
/// Keccak-f[1600] as a sponge over the trace's field elements: rate 17
/// words, 256-bit digests, vectorised across `VECTOR_LEN` lanes.
type Hash = PaddingFreeSponge<KeccakF, 25, 17, 4>;
type FieldHash = SerializingHasher<Hash>;
type Compress = CompressionFunctionFromHasher<Hash, 2, 4>;
/// Eight salt elements (about 248 bits) per leaf, as many bits as the digest.
const SALT_ELEMS: usize = 8;
type ValMmcs = MerkleTreeHidingMmcs<
    [F; VECTOR_LEN],
    [u64; VECTOR_LEN],
    FieldHash,
    Compress,
    StdRng,
    2,
    4,
    SALT_ELEMS,
>;
type ExtMmcs = ExtensionMmcs<F, Challenge, ValMmcs>;
type Pcs = HidingFriPcs<F, Radix2DitParallel<F>, ValMmcs, ExtMmcs, StdRng>;
type Challenger = SerializingChallenger32<F, HashChallenger<u8, Keccak256Hash, 32>>;
type Config = StarkConfig<Pcs, Challenge, Challenger>;
/// The transcript starts from this, so a proof of this protocol is not one of
/// any other built from the same pieces.
const TRANSCRIPT_DOMAIN: &[u8] = b"ZOKA QUANTIC transfer proof v3";
type Columns<T> = Poseidon2Cols<T, 32, 3, 0, 4, ROUNDS>;
const HASH_COLS: usize = num_cols::<32, 3, 0, 4, ROUNDS>();
const MAX_PROOF_BYTES: usize = 16 * 1024 * 1024;
const RANDOM_CODEWORDS: usize = 8;
const QUERIES: usize = 160;
const LOG_BLOWUP: usize = 3;

fn config() -> Result<Config, Error> {
    config_with(TRANSCRIPT_DOMAIN)
}

/// The proof configuration, its transcript started from `domain`: each
/// circuit has its own, so a proof of one is never a proof of another.
fn config_with(domain: &[u8]) -> Result<Config, Error> {
    // OS-seeded CSPRNGs for every fresh prover configuration. No fixed masks.
    let rng = || {
        StdRng::try_from_rng(&mut rand::rngs::SysRng)
            .map_err(|_| Error::Proof("operating-system randomness unavailable".into()))
    };
    let sponge = Hash::new(KeccakF {});
    let mmcs = ValMmcs::new(FieldHash::new(sponge), Compress::new(sponge), 0, rng()?);
    let fri = FriParameters {
        log_blowup: LOG_BLOWUP,
        log_final_poly_len: 0,
        max_log_arity: 1,
        num_queries: QUERIES,
        batch_proof_of_work_bits: 0,
        commit_proof_of_work_bits: 0,
        query_proof_of_work_bits: 0,
        mmcs: ExtMmcs::new(mmcs.clone()),
    };
    let pcs = Pcs::new(
        Radix2DitParallel::default(),
        mmcs,
        fri,
        RANDOM_CODEWORDS,
        rng()?,
    );
    Ok(Config::new(pcs, challenger_with(domain)))
}

#[cfg(test)]
fn challenger() -> Challenger {
    challenger_with(TRANSCRIPT_DOMAIN)
}

fn challenger_with(domain: &[u8]) -> Challenger {
    Challenger::from_hasher(domain.to_vec(), Keccak256Hash {})
}

#[derive(Clone)]
enum Source {
    Constant(u32),
    Register(usize),
    Public(usize),
    Limb(usize),
    Select { bit: usize, zero: usize, one: usize },
}
impl Source {
    fn value(&self, r: &[F], public: &[F]) -> F {
        match *self {
            Self::Constant(x) => F::from_u32(x),
            Self::Register(i) => r[i],
            Self::Public(i) => public[i],
            Self::Limb(i) => (0..16).map(|b| r[i + b] * F::from_u32(1 << b)).sum(),
            Self::Select { bit, zero, one } => r[zero] + r[bit] * (r[one] - r[zero]),
        }
    }
    fn expr<AB: AirBuilder<F = F>>(&self, r: &[AB::Var], public: &[AB::PublicVar]) -> AB::Expr {
        match *self {
            Self::Constant(x) => AB::Expr::from(F::from_u32(x)),
            Self::Register(i) => r[i].into(),
            Self::Public(i) => public[i].into(),
            Self::Limb(i) => (0..16).map(|b| r[i + b] * F::from_u32(1 << b)).sum(),
            Self::Select { bit, zero, one } => r[zero] + r[bit] * (r[one] - r[zero]),
        }
    }
}

struct HashJob {
    message: Vec<Source>,
    result: usize,
}
struct NoteLayout {
    owner: usize,
    rho: usize,
    rcm: usize,
    bits: usize,
    hide: usize,
    commitment: usize,
}
struct InputLayout {
    note: NoteLayout,
    key: usize,
    /// The nullifier key `H(key)`, in a program with keyed nullifiers.
    nk: Option<usize>,
    nullifier: usize,
    index: usize,
    siblings: usize,
}
struct Program {
    registers: usize,
    inputs: Vec<InputLayout>,
    outputs: Vec<NoteLayout>,
    jobs: Vec<HashJob>,
    bindings: Vec<(usize, usize)>,
    /// Per input, the root its path computes and its value's bits: the root
    /// has to be the anchor unless the note is worth nothing.
    anchors: Vec<(usize, usize)>,
    bits: Vec<usize>,
    carries: usize,
    public_count: usize,
    rows: usize,
}

impl Program {
    fn alloc(&mut self, n: usize) -> usize {
        let start = self.registers;
        self.registers += n;
        start
    }
    fn bit_registers(&mut self, n: usize) -> usize {
        let start = self.alloc(n);
        self.bits.extend(start..start + n);
        start
    }
    fn hash(&mut self, domain: u32, message: Vec<Source>, result: usize) {
        let mut words = vec![Source::Constant(domain), Source::Public(1)];
        words.extend(message);
        words.push(Source::Constant(1));
        words.resize(words.len().div_ceil(RATE) * RATE, Source::Constant(0));
        self.jobs.push(HashJob {
            message: words,
            result,
        });
    }
    /// Registers of a note and its two jobs, `hide = H(owner ‖ rcm)` and
    /// `cm = H(rho ‖ value ‖ hide)` (see `model::Note`).
    fn note(&mut self) -> NoteLayout {
        let note = NoteLayout {
            owner: self.alloc(WORDS),
            rho: self.alloc(WORDS),
            rcm: self.alloc(WORDS),
            bits: self.bit_registers(64),
            hide: self.alloc(WORDS),
            commitment: self.alloc(WORDS),
        };
        self.hash(
            crypto::HIDE,
            (note.owner..note.owner + WORDS)
                .chain(note.rcm..note.rcm + WORDS)
                .map(Source::Register)
                .collect(),
            note.hide,
        );
        let mut fields = (note.rho..note.rho + WORDS)
            .map(Source::Register)
            .collect::<Vec<_>>();
        fields.extend((0..4).map(|i| Source::Limb(note.bits + i * 16)));
        fields.extend((note.hide..note.hide + WORDS).map(Source::Register));
        self.hash(crypto::NOTE, fields, note.commitment);
        note
    }
    /// `n >= 1`: output `rho`s come from the first nullifier. A coinbase has
    /// no inputs and no proof (`transaction::Transaction::verify`).
    fn new(n: usize, m: usize) -> Self {
        Self::with_nullifiers(n, m, false)
    }
    /// The program whose nullifiers are `H(spending key ‖ rho)` or, with
    /// `keyed`, `H(nk ‖ rho)` with `nk = H(spending key)`
    /// ([`crate::model::keyed_nullifiers`]): one job more per input.
    fn with_nullifiers(n: usize, m: usize, keyed: bool) -> Self {
        assert!(n >= 1, "a proven transfer spends at least one note");
        let mut p = Self {
            registers: 0,
            inputs: vec![],
            outputs: vec![],
            jobs: vec![],
            bindings: vec![],
            anchors: vec![],
            bits: vec![],
            carries: 0,
            public_count: 26 + WORDS * (n + m) + 32,
            rows: 0,
        };
        for i in 0..n {
            let key = p.alloc(WORDS);
            let note = p.note();
            // Reorder owner derivation before its note commitment.
            let note_jobs = p.jobs.split_off(p.jobs.len() - 2);
            p.hash(
                crypto::OWNER,
                (key..key + WORDS).map(Source::Register).collect(),
                note.owner,
            );
            p.jobs.extend(note_jobs);
            let nullifier = p.alloc(WORDS);
            let mut nk_register = None;
            if keyed {
                // nk = H(key), then nf = H(nk ‖ rho): the same key that
                // proves the owner makes the nullifier key, so a note has
                // one nullifier, and a full view key that holds nk finds it.
                let nk = p.alloc(WORDS);
                nk_register = Some(nk);
                p.hash(
                    crypto::NULLIFIER_KEY,
                    (key..key + WORDS).map(Source::Register).collect(),
                    nk,
                );
                p.hash(
                    crypto::KEYED_NULLIFIER,
                    (nk..nk + WORDS)
                        .chain(note.rho..note.rho + WORDS)
                        .map(Source::Register)
                        .collect(),
                    nullifier,
                );
            } else {
                p.hash(
                    crypto::NULLIFIER,
                    (key..key + WORDS)
                        .chain(note.rho..note.rho + WORDS)
                        .map(Source::Register)
                        .collect(),
                    nullifier,
                );
            }
            p.bindings
                .extend((0..WORDS).map(|j| (nullifier + j, 26 + i * WORDS + j)));
            let index = p.bit_registers(DEPTH);
            let siblings = p.alloc(DEPTH * WORDS);
            let mut current = note.commitment;
            for depth in 0..DEPTH {
                let sibling = siblings + depth * WORDS;
                let next = p.alloc(WORDS);
                let mut fields = vec![Source::Constant(depth as u32)];
                fields.extend((0..WORDS).map(|j| Source::Select {
                    bit: index + depth,
                    zero: current + j,
                    one: sibling + j,
                }));
                fields.extend((0..WORDS).map(|j| Source::Select {
                    bit: index + depth,
                    zero: sibling + j,
                    one: current + j,
                }));
                p.hash(crypto::TREE, fields, next);
                current = next;
            }
            // In the anchor's tree, unless worth nothing: a padding input.
            p.anchors.push((current, note.bits));
            p.inputs.push(InputLayout {
                note,
                key,
                nk: nk_register,
                nullifier,
                index,
                siblings,
            });
        }
        let first = p.inputs[0].nullifier;
        for i in 0..m {
            let note = p.note();
            // The output's rho is H(first nullifier ‖ i), never the sender's
            // choice: no two notes on a chain can share a nullifier.
            let note_jobs = p.jobs.split_off(p.jobs.len() - 2);
            let mut fields = (first..first + WORDS)
                .map(Source::Register)
                .collect::<Vec<_>>();
            fields.push(Source::Constant(i as u32));
            p.hash(crypto::RHO, fields, note.rho);
            p.jobs.extend(note_jobs);
            p.bindings
                .extend((0..WORDS).map(|j| (note.commitment + j, 26 + (n + i) * WORDS + j)));
            p.outputs.push(note);
        }
        p.carries = p.bit_registers(15);
        let operations: usize = p.jobs.iter().map(|h| h.message.len() / RATE).sum();
        p.rows = operations.max(512).next_power_of_two();
        p
    }
    fn operations(&self) -> usize {
        self.jobs.iter().map(|j| j.message.len() / RATE).sum()
    }

    fn trace(&self, s: &Statement, w: &Witness) -> Result<RowMajorMatrix<F>, Error> {
        let (registers, public) = self.witness(s, w)?;
        let (trace, registers) = self.hash_trace(registers, &public);
        self.check(&registers, &public, w)?;
        Ok(trace)
    }

    /// The registers a witness fills (notes, keys, paths, carries), before
    /// the jobs compute theirs, and the public values; the host checks that
    /// need no hash first. Shared by both circuits (see [`narrow`]).
    fn witness(&self, s: &Statement, w: &Witness) -> Result<(Vec<F>, Vec<F>), Error> {
        if w.inputs.len() != self.inputs.len() || w.outputs.len() != self.outputs.len() {
            return Err(Error::Shape);
        }
        let public = s.public_values()?;
        let mut registers = vec![F::ZERO; self.registers];
        fn bits(r: &mut [F], start: usize, value: u64, count: usize) {
            for i in 0..count {
                r[start + i] = F::from_bool((value >> i) & 1 == 1)
            }
        }
        fn note(r: &mut [F], layout: &NoteLayout, n: &Note) -> Result<(), Error> {
            r[layout.owner..layout.owner + WORDS].copy_from_slice(&n.owner.fields()?);
            r[layout.rho..layout.rho + WORDS].copy_from_slice(&n.rho.fields()?);
            r[layout.rcm..layout.rcm + WORDS].copy_from_slice(&n.rcm.fields()?);
            bits(r, layout.bits, n.value, 64);
            Ok(())
        }
        for (layout, input) in self.inputs.iter().zip(&w.inputs) {
            if input.key.owner(s.network) != input.note.owner {
                return Err(Error::Witness("owner"));
            }
            note(&mut registers, &layout.note, &input.note)?;
            registers[layout.key..layout.key + WORDS].copy_from_slice(&input.key.fields());
            // Its job recomputes it from the key; loaded here too, so that a
            // test circuit without that job still starts from the honest one.
            if let Some(nk) = layout.nk {
                registers[nk..nk + WORDS]
                    .copy_from_slice(&input.key.nullifier_key(s.network).fields()?);
            }
            bits(
                &mut registers,
                layout.index,
                u64::from(input.path.index),
                DEPTH,
            );
            for (d, sibling) in input.path.siblings.iter().enumerate() {
                registers[layout.siblings + d * WORDS..layout.siblings + (d + 1) * WORDS]
                    .copy_from_slice(&sibling.fields()?);
            }
        }
        for (i, (layout, n)) in self.outputs.iter().zip(&w.outputs).enumerate() {
            if n.rho != crate::model::transfer_rho(s.network, s.nullifiers[0], i)? {
                return Err(Error::Witness("output rho"));
            }
            note(&mut registers, layout, n)?;
        }
        let incoming: u128 = w
            .inputs
            .iter()
            .map(|i| u128::from(i.note.value))
            .sum::<u128>()
            + u128::from(s.minted);
        let outgoing: u128 =
            w.outputs.iter().map(|o| u128::from(o.value)).sum::<u128>() + u128::from(s.fee);
        if incoming != outgoing {
            return Err(Error::Witness("balance"));
        }
        let mut carry = 0i64;
        for limb in 0..4 {
            let part = |value: u64| ((value >> (limb * 16)) & 65535) as i64;
            let delta = w.inputs.iter().map(|i| part(i.note.value)).sum::<i64>() + part(s.minted)
                - w.outputs.iter().map(|n| part(n.value)).sum::<i64>()
                - part(s.fee)
                + carry;
            if delta % 65536 != 0 {
                return Err(Error::Witness("balance limb"));
            }
            carry = delta / 65536;
            if limb < 3 {
                if !(-16..16).contains(&carry) {
                    return Err(Error::Witness("carry"));
                }
                bits(
                    &mut registers,
                    self.carries + limb * 5,
                    (carry + 16) as u64,
                    5,
                );
            }
        }
        if carry != 0 {
            return Err(Error::Witness("overflow"));
        }
        Ok((registers, public))
    }

    /// After the jobs ran: the bound registers are the public commitments
    /// and nullifiers, and every note worth something is in the anchor's tree.
    fn check(&self, registers: &[F], public: &[F], w: &Witness) -> Result<(), Error> {
        for &(r, p) in &self.bindings {
            if registers[r] != public[p] {
                return Err(Error::Witness("commitment or nullifier"));
            }
        }
        for (&(root, _), input) in self.anchors.iter().zip(&w.inputs) {
            if input.note.value != 0 && registers[root..root + WORDS] != public[10..10 + WORDS] {
                return Err(Error::Witness("membership"));
            }
        }
        Ok(())
    }

    /// Run every job in order: each writes its result into its registers.
    /// Returns the state each permutation starts from, one per operation.
    fn run_jobs(&self, registers: &mut [F], public: &[F]) -> Vec<[F; WIDTH]> {
        let permutation = default_koalabear_poseidon2_32();
        let mut hash_inputs = Vec::with_capacity(self.operations());
        for job in &self.jobs {
            let mut state = [F::ZERO; WIDTH];
            for chunk in job.message.chunks_exact(RATE) {
                for i in 0..RATE {
                    state[i] += chunk[i].value(registers, public);
                }
                hash_inputs.push(state);
                permutation.permute_mut(&mut state);
            }
            registers[job.result..job.result + WORDS].copy_from_slice(&state[..WORDS]);
        }
        hash_inputs
    }

    // Low-level trace generation is separated from host witness checks so
    // adversarial tests can recompute a fully consistent hash trace for a
    // forged balance. The verifier must reject it using AIR constraints.
    fn hash_trace(&self, mut registers: Vec<F>, public: &[F]) -> (RowMajorMatrix<F>, Vec<F>) {
        let mut hash_inputs = self.run_jobs(&mut registers, public);
        hash_inputs.resize(self.rows, [F::ZERO; WIDTH]);
        let hashes =
            generate_trace_rows::<F, GenericPoseidon2LinearLayersKoalaBear, 32, 3, 0, 4, ROUNDS>(
                hash_inputs,
                &crypto::constants(),
                LOG_BLOWUP,
            );
        let width = HASH_COLS + self.registers;
        let mut values = Vec::with_capacity(self.rows * width);
        for row in hashes.values.chunks_exact(HASH_COLS) {
            values.extend_from_slice(row);
            values.extend_from_slice(&registers);
        }
        (RowMajorMatrix::new(values, width), registers)
    }
}

/// Narrow the upstream Poseidon2 AIR to the prefix that contains its columns.
/// All its constraints are forwarded unchanged to the enclosing builder.
struct Prefix<'a, AB: AirBuilder> {
    inner: &'a mut AB,
    window: RowWindow<'a, AB::Var>,
}
impl<'a, AB: AirBuilder> AirBuilder for Prefix<'a, AB> {
    type F = AB::F;
    type Expr = AB::Expr;
    type Var = AB::Var;
    type PreprocessedWindow = AB::PreprocessedWindow;
    type MainWindow = RowWindow<'a, AB::Var>;
    type PublicVar = AB::PublicVar;
    type PeriodicVar = AB::PeriodicVar;
    fn main(&self) -> Self::MainWindow {
        self.window
    }
    fn preprocessed(&self) -> &Self::PreprocessedWindow {
        self.inner.preprocessed()
    }
    fn is_first_row(&self) -> Self::Expr {
        self.inner.is_first_row()
    }
    fn is_last_row(&self) -> Self::Expr {
        self.inner.is_last_row()
    }
    fn is_transition(&self) -> Self::Expr {
        self.inner.is_transition()
    }
    fn assert_zero<I: Into<Self::Expr>>(&mut self, x: I) {
        self.inner.assert_zero(x)
    }
    fn public_values(&self) -> &[Self::PublicVar] {
        self.inner.public_values()
    }
    fn periodic_values(&self) -> &[Self::PeriodicVar] {
        self.inner.periodic_values()
    }
}

struct TransferAir {
    program: Program,
    hash: HashAir,
}
impl TransferAir {
    fn new(n: usize, m: usize) -> Self {
        Self::of(Program::new(n, m))
    }
    /// The relation of version 5 on the wide trace: what the register sweep
    /// of `mutations` checks. No proof of version 5 is ever wide.
    #[cfg(test)]
    fn keyed(n: usize, m: usize) -> Self {
        Self::of(Program::with_nullifiers(n, m, true))
    }
    fn of(program: Program) -> Self {
        Self {
            program,
            hash: HashAir::new(crypto::constants()),
        }
    }
}
impl BaseAir<F> for TransferAir {
    fn width(&self) -> usize {
        HASH_COLS + self.program.registers
    }
    fn num_public_values(&self) -> usize {
        self.program.public_count
    }
    fn num_periodic_columns(&self) -> usize {
        self.program.operations()
    }
    fn periodic_columns(&self) -> Cow<'_, [Vec<F>]> {
        Cow::Owned(
            (0..self.program.operations())
                .map(|i| {
                    let mut col = vec![F::ZERO; self.program.rows];
                    col[i] = F::ONE;
                    col
                })
                .collect(),
        )
    }
    fn max_constraint_degree(&self) -> Option<usize> {
        Some(3)
    }
}
impl<AB: AirBuilder<F = F>> Air<AB> for TransferAir {
    fn eval(&self, b: &mut AB) {
        let window = b.main();
        let local = window.current_slice();
        let next = window.next_slice();
        self.hash.eval(&mut Prefix {
            inner: b,
            window: RowWindow::from_two_rows(&local[..HASH_COLS], &next[..HASH_COLS]),
        });
        let cols: &Columns<AB::Var> = local[..HASH_COLS].borrow();
        let following: &Columns<AB::Var> = next[..HASH_COLS].borrow();
        let output = &cols.ending_full_rounds[3].post;
        let r = &local[HASH_COLS..];
        let nr = &next[HASH_COLS..];
        for i in 0..r.len() {
            b.when_transition().assert_eq(r[i], nr[i]);
        }
        for &bit in &self.program.bits {
            b.when_first_row().assert_bool(r[bit]);
        }
        let public = b.public_values().to_vec();
        for &(register, p) in &self.program.bindings {
            b.when_first_row().assert_eq(r[register], public[p]);
        }
        // (root − anchor) · Σ limbs = 0: the note is in the anchor's tree
        // unless it is worth nothing. The limbs are range-checked 16-bit
        // sums of bits, so their sum is below 2^18 and zero only for a zero
        // value: a padding input (`transaction::transfer`) needs no tree, and
        // every note worth anything does.
        for &(root, bits) in &self.program.anchors {
            let worth: AB::Expr = (0..4)
                .map(|limb| Source::Limb(bits + limb * 16).expr::<AB>(r, &public))
                .sum();
            for j in 0..WORDS {
                let gap: AB::Expr = r[root + j].into() - public[10 + j].into();
                b.when_first_row().assert_zero(gap * worth.dup());
            }
        }
        let selectors = b.periodic_values().to_vec();
        let mut row = 0;
        for job in &self.program.jobs {
            let chunks = job.message.chunks_exact(RATE).collect::<Vec<_>>();
            for (j, chunk) in chunks.iter().enumerate() {
                let selector: AB::Expr = selectors[row].into();
                if j == 0 {
                    for i in 0..RATE {
                        b.when(selector.dup())
                            .assert_eq(cols.inputs[i], chunk[i].expr::<AB>(r, &public));
                    }
                    for i in RATE..WIDTH {
                        b.when(selector.dup()).assert_zero(cols.inputs[i]);
                    }
                }
                if j + 1 < chunks.len() {
                    for i in 0..RATE {
                        b.when(selector.dup()).assert_eq(
                            following.inputs[i],
                            output[i] + chunks[j + 1][i].expr::<AB>(r, &public),
                        );
                    }
                    for i in RATE..WIDTH {
                        b.when(selector.dup())
                            .assert_eq(following.inputs[i], output[i]);
                    }
                } else {
                    for i in 0..WORDS {
                        b.when(selector.dup())
                            .assert_eq(output[i], r[job.result + i]);
                    }
                }
                row += 1;
            }
        }
        // Integer balance in base 2^16; every amount and signed carry is range
        // constrained. Bounds are far below the field modulus, so modular
        // wraparound cannot create money.
        let carry = |limb: usize| -> AB::Expr {
            (0..5)
                .map(|bit| r[self.program.carries + limb * 5 + bit] * F::from_u32(1 << bit))
                .sum::<AB::Expr>()
                - F::from_u32(16)
        };
        for limb in 0..4 {
            let mut balance: AB::Expr = public[6 + limb].into();
            balance -= public[2 + limb].into();
            for input in &self.program.inputs {
                balance += Source::Limb(input.note.bits + limb * 16).expr::<AB>(r, &public);
            }
            for out in &self.program.outputs {
                balance -= Source::Limb(out.bits + limb * 16).expr::<AB>(r, &public);
            }
            if limb > 0 {
                balance += carry(limb - 1);
            }
            if limb < 3 {
                balance -= carry(limb) * F::from_u32(65536);
            }
            b.when_first_row().assert_zero(balance);
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ProofEnvelope {
    pub version: u32,
    pub proof: Vec<u8>,
}

pub fn prove_transfer(statement: &Statement, witness: &Witness) -> Result<ProofEnvelope, Error> {
    let public = statement.public_values()?;
    if statement.nullifiers.is_empty() {
        return Err(Error::Shape);
    }
    let air = TransferAir::new(statement.nullifiers.len(), statement.commitments.len());
    let trace = air.program.trace(statement, witness)?;
    let proof =
        prove(&config()?, &air, trace, &public).map_err(|e| Error::Proof(format!("{e:?}")))?;
    let bytes = postcard::to_allocvec(&proof).map_err(|e| Error::Proof(e.to_string()))?;
    if bytes.len() > MAX_PROOF_BYTES {
        return Err(Error::Proof("proof exceeds protocol limit".into()));
    }
    Ok(ProofEnvelope {
        version: VERSION,
        proof: bytes,
    })
}

/// The proof of version 3: the first circuit, one column per register.
pub const PROOF_V3: u32 = VERSION;
/// The same relation on a narrow trace ([`narrow`]): much smaller proofs.
pub const PROOF_V4: u32 = narrow::PROOF_VERSION;
/// Version 4 with the nullifier from the nullifier key, `H(nk ‖ rho)`: the
/// circuit of a network with [`crate::model::keyed_nullifiers`] (the
/// mainnet), and only of one.
pub const PROOF_V5: u32 = narrow::KEYED_PROOF_VERSION;

/// Whether a proof of `version` computes the nullifiers `network` uses.
/// Versions 3 and 4 never prove on a network with keyed nullifiers and
/// version 5 only on one: each network has one nullifier per note.
pub fn proof_fits_network(version: u32, network: u8) -> bool {
    match version {
        PROOF_V3 | PROOF_V4 => !crate::model::keyed_nullifiers(network),
        PROOF_V5 => crate::model::keyed_nullifiers(network),
        _ => false,
    }
}

/// A proof of `version` ([`PROOF_V3`], [`PROOF_V4`] or [`PROOF_V5`]). Which
/// one a block accepts is the chain's rule ([`crate::ledger`] callers), not
/// this one's.
pub fn prove_transfer_as(
    statement: &Statement,
    witness: &Witness,
    version: u32,
) -> Result<ProofEnvelope, Error> {
    if !proof_fits_network(version, statement.network) {
        return Err(Error::Network);
    }
    match version {
        PROOF_V3 => prove_transfer(statement, witness),
        PROOF_V4 => narrow::prove(statement, witness),
        PROOF_V5 => narrow::prove_keyed(statement, witness),
        _ => Err(Error::Encoding),
    }
}

/// Check `envelope` with the circuit of the version it declares.
pub fn verify_transfer(statement: &Statement, envelope: &ProofEnvelope) -> Result<(), Error> {
    if !proof_fits_network(envelope.version, statement.network) {
        return Err(Error::Network);
    }
    match envelope.version {
        PROOF_V3 => verify_wide(statement, envelope),
        PROOF_V4 => narrow::verify(statement, envelope),
        PROOF_V5 => narrow::verify_keyed(statement, envelope),
        _ => Err(Error::Encoding),
    }
}

fn verify_wide(statement: &Statement, envelope: &ProofEnvelope) -> Result<(), Error> {
    let public = statement.public_values()?;
    if envelope.version != VERSION || envelope.proof.len() > MAX_PROOF_BYTES {
        return Err(Error::Encoding);
    }
    if statement.nullifiers.is_empty() {
        return Err(Error::Shape);
    }
    let air = TransferAir::new(statement.nullifiers.len(), statement.commitments.len());
    guarded(|| {
        let (proof, rest): (Proof<Config>, &[u8]) =
            postcard::take_from_bytes(&envelope.proof).map_err(|_| Error::Encoding)?;
        if !rest.is_empty()
            || postcard::to_allocvec(&proof).map_err(|_| Error::Encoding)? != envelope.proof
        {
            return Err(Error::Encoding);
        }
        // Reject alternative trace lengths: program selectors have a fixed period.
        if proof.degree_bits != air.program.rows.ilog2() as usize + 1 {
            return Err(Error::Shape);
        }
        verify(&config()?, &air, &proof, &public).map_err(|e| Error::Proof(format!("{e:?}")))
    })
}

/// Runs the part of a verification that reads a stranger's bytes with a
/// young proof system. If any of them makes it panic, that proof is invalid:
/// a refusal like any other. A node checks proofs while it holds its state
/// and mempool locks, and a panic there would poison both and leave it
/// refusing every later request. No such proof is known (`fuzzing` deforms
/// them by the thousand); this is for the one nobody found yet.
///
/// Where a build aborts on panic there is nothing to catch. WebAssembly
/// does, and wallets do not verify the proofs of others.
fn guarded(check: impl FnOnce() -> Result<(), Error>) -> Result<(), Error> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(check)).unwrap_or_else(|_| {
        Err(Error::Proof(
            "the verifier panicked: the proof is refused".into(),
        ))
    })
}

/// The shape of a proof's encoding, for mutations that keep it decodable
/// (see [`crate::fuzzing::tree`]). `None` if `bytes` are not a proof.
#[cfg(test)]
pub(crate) fn proof_tree(bytes: &[u8]) -> Option<crate::fuzzing::tree::Node> {
    let (proof, rest): (Proof<Config>, &[u8]) = postcard::take_from_bytes(bytes).ok()?;
    if !rest.is_empty() {
        return None;
    }
    crate::fuzzing::tree::capture(&proof).ok()
}

/// Version 4: the same program on a narrow trace.
pub mod narrow;
/// The soundness margin of every shape, term by term, and what candidates cost.
#[cfg(test)]
mod margin;
/// Every register of the circuit changed one at a time (soundness sweep).
#[cfg(test)]
mod mutations;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::Digest;

    fn fixture() -> (Statement, Witness) {
        let network = 3;
        let key = SpendKey::from_seed(&[1; 32], network, 0).unwrap();
        let other = SpendKey::from_seed(&[2; 32], network, 0).unwrap();
        let note = Note {
            owner: key.owner(network),
            rho: Digest([12; WORDS]),
            rcm: Digest([13; WORDS]),
            value: 1000,
        };
        let first = note.nullifier(&key, network).unwrap();
        let rho = |i| crate::model::transfer_rho(network, first, i).unwrap();
        let path = MerklePath {
            index: 17,
            siblings: std::array::from_fn(|i| Digest([i as u32 + 100; WORDS])),
        };
        let anchor = path
            .root(network, note.commitment(network).unwrap())
            .unwrap();
        let outputs = vec![
            Note {
                owner: other.owner(network),
                rho: rho(0),
                rcm: Digest([21; WORDS]),
                value: 600,
            },
            Note {
                owner: key.owner(network),
                rho: rho(1),
                rcm: Digest([22; WORDS]),
                value: 395,
            },
        ];
        let witness = Witness {
            inputs: vec![Input { key, note, path }, padding(network, 3)],
            outputs,
        };
        let statement = Statement::from_witness(network, anchor, 5, 0, [7; 32], &witness).unwrap();
        (statement, witness)
    }

    /// An input worth nothing in no tree, as `transaction::transfer` pads
    /// with, from a fixed seed.
    fn padding(network: u8, seed: u8) -> Input {
        let key = SpendKey::from_seed(&[seed; 32], network, 0).unwrap();
        Input {
            note: Note {
                owner: key.owner(network),
                rho: Digest([30 + seed as u32; WORDS]),
                rcm: Digest([40 + seed as u32; WORDS]),
                value: 0,
            },
            key,
            path: MerklePath {
                index: 0,
                siblings: [Digest::ZERO; DEPTH],
            },
        }
    }

    #[test]
    fn complete_transfer_binds_membership_balance_authority_and_effects() {
        let (s, w) = fixture();
        let started = std::time::Instant::now();
        let proof = prove_transfer(&s, &w).unwrap();
        eprintln!(
            "private transfer: {} bytes, {:?} proving",
            proof.proof.len(),
            started.elapsed()
        );
        verify_transfer(&s, &proof).unwrap();
        for field in 0..7 {
            let mut tampered = s.clone();
            match field {
                0 => tampered.fee += 1,
                1 => tampered.anchor.0[0] += 1,
                2 => tampered.nullifiers[0].0[0] += 1,
                3 => tampered.commitments[0].0[0] += 1,
                4 => tampered.binding[0] ^= 1,
                5 => tampered.network = 2,
                _ => tampered.version = 1,
            }
            assert!(
                verify_transfer(&tampered, &proof).is_err(),
                "public field {field}"
            );
        }
        let mut broken = proof.clone();
        let last = broken.proof.len() - 1;
        broken.proof[last] ^= 1;
        assert!(verify_transfer(&s, &broken).is_err());
        let mut extra = proof.clone();
        extra.proof.push(0);
        assert!(verify_transfer(&s, &extra).is_err());
        let second = prove_transfer(&s, &w).unwrap();
        verify_transfer(&s, &second).unwrap();
        assert_ne!(proof.proof, second.proof, "independent hiding randomness");
    }

    #[test]
    fn a_verifier_that_panics_refuses_the_proof() {
        assert!(guarded(|| Ok(())).is_ok());
        assert!(matches!(guarded(|| Err(Error::Shape)), Err(Error::Shape)));
        let caught = guarded(|| {
            let empty: Vec<u32> = Vec::new();
            // What a missing length check looks like from the inside.
            let _ = empty[std::hint::black_box(3)];
            Ok(())
        });
        assert!(matches!(caught, Err(Error::Proof(_))));
        // And the next proof is checked as if nothing had happened.
        assert!(guarded(|| Ok(())).is_ok());
    }

    /// The exemption from membership is for notes worth nothing only. A
    /// padding input given a value, with an output raised by as much so the
    /// balance holds, is a note out of no tree: the anchor refuses it, in
    /// the host check and in the AIR, every hash recomputed.
    #[test]
    fn a_padding_input_cannot_bring_value() {
        let (s, mut w) = fixture();
        assert_eq!(w.inputs[1].note.value, 0);
        w.inputs[1].note.value = 100;
        w.outputs[0].value += 100;
        let forged = Statement::from_witness(3, s.anchor, s.fee, 0, [7; 32], &w).unwrap();
        assert!(matches!(
            prove_transfer(&forged, &w),
            Err(Error::Witness("membership"))
        ));

        let air = TransferAir::new(2, 2);
        let public = s.public_values().unwrap();
        let trace = air.program.trace(&s, &fixture().1).unwrap();
        let mut registers = trace.values[HASH_COLS..trace.width].to_vec();
        // Value 100 = bits 2, 5 and 6 of the padding note; 600 + 100 = 700
        // for the first output, whose bits are rewritten from scratch.
        let padding = air.program.inputs[1].note.bits;
        for bit in [2, 5, 6] {
            registers[padding + bit] = F::ONE;
        }
        let output = air.program.outputs[0].bits;
        for bit in 0..64 {
            registers[output + bit] = F::from_bool((700u64 >> bit) & 1 == 1);
        }
        let (forged, registers) = air.program.hash_trace(registers, &public);
        let mut forged_public = public.clone();
        for &(r, p) in &air.program.bindings {
            forged_public[p] = registers[r];
        }
        let report = p3_air::check_all_constraints(&air, &forged, &forged_public, Some(1));
        assert!(!report.is_ok(), "a padding input brought value");
        // With the value back to zero the same trace is accepted: the change
        // that made it fail was only that.
        let honest = air.program.trace(&s, &fixture().1).unwrap();
        assert!(p3_air::check_all_constraints(&air, &honest, &public, Some(1)).is_ok());
    }

    #[test]
    fn witness_rejects_wrong_owner_inflation_and_foreign_tree() {
        let (s, mut w) = fixture();
        w.outputs[0].value += 1;
        assert!(prove_transfer(&s, &w).is_err());
        let (s, mut w) = fixture();
        w.inputs[0].key = SpendKey::from_seed(&[99; 32], 3, 0).unwrap();
        assert!(prove_transfer(&s, &w).is_err());
        let (s, mut w) = fixture();
        w.inputs[0].path.siblings[0].0[0] += 1;
        assert!(prove_transfer(&s, &w).is_err());
        // A sender cannot pick an output rho (Faerie Gold): a reused one,
        // even with every public commitment recomputed, is refused.
        let (_, mut w) = fixture();
        w.outputs[1].rho = w.outputs[0].rho;
        let s = Statement::from_witness(3, s.anchor, 5, 0, [7; 32], &w).unwrap();
        assert!(matches!(
            prove_transfer(&s, &w),
            Err(Error::Witness("output rho"))
        ));
    }

    #[test]
    fn air_itself_rejects_forged_private_registers() {
        let (s, w) = fixture();
        let air = TransferAir::new(2, 2);
        let public = s.public_values().unwrap();
        let original = air.program.trace(&s, &w).unwrap();
        p3_air::check_constraints(&air, &original, &public);
        // Tamper every row consistently, bypassing all host witness checks.
        // Ownership, balance/ranges and Merkle path are enforced by the AIR.
        for register in [
            air.program.inputs[0].key,
            air.program.inputs[0].note.bits,
            air.program.inputs[0].note.rcm,
            air.program.inputs[0].index,
            air.program.inputs[0].siblings,
            air.program.outputs[0].bits,
            air.program.outputs[0].rho,
            air.program.outputs[0].rcm,
            air.program.carries,
        ] {
            let mut trace = original.clone();
            for row in trace.values.chunks_exact_mut(trace.width) {
                row[HASH_COLS + register] += F::ONE;
            }
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                p3_air::check_constraints(&air, &trace, &public)
            }))
            .is_err());
        }
    }

    #[test]
    fn air_rejects_inflation_after_recomputing_all_hashes_and_public_outputs() {
        let (s, w) = fixture();
        let air = TransferAir::new(2, 2);
        let public = s.public_values().unwrap();
        let trace = air.program.trace(&s, &w).unwrap();
        assert!(p3_air::check_all_constraints(&air, &trace, &public, Some(8)).is_ok());
        // Change the first output 600 -> 601, preserving boolean amount bits,
        // and honestly recompute every Poseidon permutation and its public cm.
        let mut registers = trace.values[HASH_COLS..trace.width].to_vec();
        let output = air.program.outputs[0].bits;
        assert_eq!(registers[output], F::ZERO);
        registers[output] = F::ONE;
        let (forged, registers) = air.program.hash_trace(registers, &public);
        let mut forged_public = public.clone();
        for &(r, p) in &air.program.bindings {
            forged_public[p] = registers[r];
        }
        assert!(!p3_air::check_all_constraints(&air, &forged, &forged_public, Some(8)).is_ok());
        // A bogus bit value cannot encode an amount outside the u64 range.
        let mut registers = trace.values[HASH_COLS..trace.width].to_vec();
        registers[output] = F::from_u32(2);
        let (forged, registers) = air.program.hash_trace(registers, &public);
        for &(r, p) in &air.program.bindings {
            forged_public[p] = registers[r];
        }
        assert!(!p3_air::check_all_constraints(&air, &forged, &forged_public, Some(8)).is_ok());
    }

    #[test]
    fn air_rejects_a_chosen_output_rho_after_recomputing_every_hash() {
        let (s, w) = fixture();
        let air = TransferAir::new(2, 2);
        let public = s.public_values().unwrap();
        let trace = air.program.trace(&s, &w).unwrap();
        // Overwrite the second output's rho with the first one's and redo
        // all permutations: the RHO job's result no longer matches.
        let mut registers = trace.values[HASH_COLS..trace.width].to_vec();
        let (from, to) = (air.program.outputs[0].rho, air.program.outputs[1].rho);
        for i in 0..WORDS {
            registers[to + i] = registers[from + i];
        }
        let (mut forged, registers) = air.program.hash_trace(registers, &public);
        // hash_trace writes the true rho back; force the chosen one again.
        for row in forged.values.chunks_exact_mut(forged.width) {
            for i in 0..WORDS {
                row[HASH_COLS + to + i] = registers[from + i];
            }
        }
        let mut forged_public = public.clone();
        for &(r, p) in &air.program.bindings {
            forged_public[p] = registers[r];
        }
        assert!(!p3_air::check_all_constraints(&air, &forged, &forged_public, Some(8)).is_ok());
    }

    #[test]
    fn parameter_soundness_estimates_cover_every_supported_shape() {
        use p3_field::coset::TwoAdicMultiplicativeCoset;
        use p3_uni_stark::{AirLayout, OpeningShape, ProvenSecurity, StarkSecurityParams};
        // This is the upstream classical algebraic estimator with an explicit
        // 128-bit collision-resistance assumption. It is not a PQ/ZK audit.
        for n in TRANSFER_INPUTS {
            for m in [TRANSFER_OUTPUTS] {
                let air = TransferAir::new(n, m);
                let fri = FriParameters::<()> {
                    log_blowup: LOG_BLOWUP,
                    log_final_poly_len: 0,
                    max_log_arity: 1,
                    num_queries: QUERIES,
                    batch_proof_of_work_bits: 0,
                    commit_proof_of_work_bits: 0,
                    query_proof_of_work_bits: 0,
                    mmcs: (),
                };
                let params = StarkSecurityParams::from_air::<F, Challenge, _>(
                    fri.security_regime(),
                    &air,
                    AirLayout::from_air::<F>(&air),
                    TwoAdicMultiplicativeCoset::new(F::ONE, air.program.rows.ilog2() as usize)
                        .unwrap(),
                    247,
                    128,
                    2,
                    OpeningShape::hiding(RANDOM_CODEWORDS),
                    fri.grinding_sites(),
                );
                let bits = ProvenSecurity::compute_from_proof(
                    air.program.rows.ilog2() as usize + 1,
                    &params,
                )
                .security_bits();
                assert!(
                    bits >= 100,
                    "{n} inputs, {m} outputs: only {bits} estimated classical bits"
                );
                if (n, m) == (2, 2) || (n, m) == (8, 2) {
                    eprintln!("shape {n}x{m}: {bits} estimated classical soundness bits (explicit hash assumption)");
                }
            }
        }
    }

    #[test]
    fn maximum_shape_and_u64_carries_prove_and_verify() {
        use crate::ledger::NoteTree;
        let key = SpendKey::from_seed(&[42; 32], 3, 0).unwrap();
        let mut tree = NoteTree::new(3).unwrap();
        // Eight notes of nearly 2^62 each: more than one u64 holds, so the
        // two outputs carry across every limb.
        let notes: Vec<_> = (0..MAX_INPUTS)
            .map(|i| Note {
                owner: key.owner(3),
                rho: Digest([100 + i as u32; WORDS]),
                rcm: Digest([150 + i as u32; WORDS]),
                value: u64::MAX / 4 - i as u64 * 1000,
            })
            .collect();
        let first = notes[0].nullifier(&key, 3).unwrap();
        for note in &notes {
            tree.append(note.commitment(3).unwrap()).unwrap();
        }
        let inputs = notes
            .iter()
            .enumerate()
            .map(|(i, note)| Input {
                key: key.clone(),
                note: note.clone(),
                path: tree.path(i as u32).unwrap(),
            })
            .collect();
        let total: u128 = notes.iter().map(|note| u128::from(note.value)).sum();
        let fee = 255;
        let first_value = u64::MAX;
        let second_value =
            u64::try_from(total - u128::from(first_value) - u128::from(fee)).unwrap();
        let outputs = [first_value, second_value]
            .into_iter()
            .enumerate()
            .map(|(i, value)| Note {
                owner: key.owner(3),
                rho: crate::model::transfer_rho(3, first, i).unwrap(),
                rcm: Digest([200 + i as u32; WORDS]),
                value,
            })
            .collect();
        let witness = Witness { inputs, outputs };
        let statement =
            Statement::from_witness(3, tree.root(), fee, 0, [42; 32], &witness).unwrap();
        let start = std::time::Instant::now();
        let proof = prove_transfer(&statement, &witness).unwrap();
        eprintln!(
            "maximum 8x2 transfer: {} proof bytes, {:?} proving",
            proof.proof.len(),
            start.elapsed()
        );
        verify_transfer(&statement, &proof).unwrap();
    }
}
