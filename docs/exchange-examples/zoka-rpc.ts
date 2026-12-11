// Deposits, finality and withdrawals against `zoka quantic-pq-wallet-rpc`.
// A sketch to copy from, not a library: your ledger replaces the console.
// Node 23.6 or later runs it as is (Node 22: add --experimental-strip-types):
//
//   ZOKA_RPC_TOKEN=... node zoka-rpc.ts address 42
//   ZOKA_RPC_TOKEN=... node zoka-rpc.ts deposits 0
//   ZOKA_RPC_TOKEN=... node zoka-rpc.ts withdraw w-2027-0001 <address> 1500000
//   ZOKA_RPC_TOKEN=... node zoka-rpc.ts withdrawal w-2027-0001
//
// ZOKA_RPC_URL defaults to http://127.0.0.1:18090/json_rpc.

const RPC = process.env.ZOKA_RPC_URL ?? "http://127.0.0.1:18090/json_rpc";
const TOKEN = process.env.ZOKA_RPC_TOKEN ?? "";

// Plain fields, no `constructor(public code ...)`: Node runs .ts files by
// stripping the types, and it refuses syntax that would need compiling.
class RpcError extends Error {
  code: number;
  constructor(code: number, message: string) {
    super(`${code}: ${message}`);
    this.code = code;
  }
}

let nextId = 1;
async function call<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
  const response = await fetch(RPC, {
    method: "POST",
    headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: nextId++, method, params }),
  });
  // A wrong token is HTTP 401; every JSON-RPC error comes with HTTP 200.
  if (!response.ok) throw new Error(`HTTP ${response.status}: ${await response.text()}`);
  const reply = await response.json();
  if (reply.error) throw new RpcError(reply.error.code, reply.error.message);
  return reply.result as T;
}

interface Deposit {
  deposit_id: string;
  txid: string;
  height: number;
  amount_atoms: number;
  amount_zka: string;
  tag: string | null; // a decimal string: tags can exceed 2^53
  confirmations: number;
  finalized: boolean;
}

interface Withdrawal {
  request_id: string;
  txid: string;
  status: "pending" | "confirmed" | "rejected" | "expired";
  confirmations: number | null;
  finalized: boolean;
  fee_atoms: number;
  reason: string | null;
}

// A deposit address for a customer. Store the tag with the customer.
async function depositAddress(customerTag: string) {
  return call<{ integrated_address: string; tag: string }>("make_integrated_address", {
    tag: customerTag,
  });
}

// Deposits ready to credit: finalized, with a tag. Credit each one once, keyed
// by deposit_id (your ledger must refuse a second credit with the same id).
async function finalizedDeposits(fromHeight: number): Promise<Deposit[]> {
  const info = await call<{ synced: boolean; not_synced_reason: string | null }>("get_info");
  if (!info.synced) throw new Error(`not in sync: ${info.not_synced_reason}`);
  const { deposits } = await call<{ deposits: Deposit[] }>("get_deposits", {
    min_height: Math.max(0, fromHeight - 30), // look back over reorganisations
  });
  return deposits.filter((deposit) => deposit.finalized && deposit.tag !== null);
}

// A withdrawal. Save requestId in your database BEFORE calling: after a
// timeout or a restart, call again with the same requestId and the same
// parameters, and you get the same withdrawal back, never a second payment.
async function withdraw(requestId: string, destination: string, amountAtoms: number) {
  return call<Withdrawal>("transfer", {
    request_id: requestId,
    destination,
    amount_atoms: amountAtoms,
  });
}

async function withdrawal(requestId: string) {
  return call<Withdrawal>("get_withdrawal", { request_id: requestId });
}

const [command, ...args] = process.argv.slice(2);
try {
  if (command === "address") {
    console.log(await depositAddress(args[0]));
  } else if (command === "deposits") {
    for (const deposit of await finalizedDeposits(Number(args[0] ?? 0))) {
      console.log(`credit ${deposit.amount_zka} to tag ${deposit.tag} once (${deposit.deposit_id})`);
    }
  } else if (command === "withdraw") {
    console.log(await withdraw(args[0], args[1], Number(args[2])));
  } else if (command === "withdrawal") {
    console.log(await withdrawal(args[0]));
  } else {
    console.log("usage: address <tag> | deposits <from_height> | withdraw <request_id> <address> <atoms> | withdrawal <request_id>");
  }
} catch (error) {
  console.error(String(error));
  process.exitCode = 1;
}
