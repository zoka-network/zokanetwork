"""Deposits, finality and withdrawals against `zoka quantic-pq-wallet-rpc`.

A sketch to copy from, not a library: your ledger replaces the prints.
Python 3.8 or later, standard library only:

    ZOKA_RPC_TOKEN=... python zoka_rpc.py address 42
    ZOKA_RPC_TOKEN=... python zoka_rpc.py deposits 0
    ZOKA_RPC_TOKEN=... python zoka_rpc.py withdraw w-2027-0001 <address> 1500000
    ZOKA_RPC_TOKEN=... python zoka_rpc.py withdrawal w-2027-0001

ZOKA_RPC_URL defaults to http://127.0.0.1:18090/json_rpc.
"""

import itertools
import json
import os
import sys
import urllib.request

RPC = os.environ.get("ZOKA_RPC_URL", "http://127.0.0.1:18090/json_rpc")
TOKEN = os.environ.get("ZOKA_RPC_TOKEN", "")
_ids = itertools.count(1)


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(f"{code}: {message}")
        self.code = code


def call(method, **params):
    body = json.dumps(
        {"jsonrpc": "2.0", "id": next(_ids), "method": method, "params": params}
    ).encode()
    request = urllib.request.Request(
        RPC,
        data=body,
        headers={"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"},
    )
    # A withdrawal proves a STARK first: give it time.
    with urllib.request.urlopen(request, timeout=120) as response:
        reply = json.load(response)
    if "error" in reply:
        raise RpcError(reply["error"]["code"], reply["error"]["message"])
    return reply["result"]


def deposit_address(customer_tag):
    """A deposit address for a customer. Store the tag with the customer."""
    return call("make_integrated_address", tag=str(customer_tag))


def finalized_deposits(from_height):
    """Deposits ready to credit: finalized, with a tag.

    Credit each one once, keyed by deposit_id (your ledger must refuse a
    second credit with the same id). Tags are decimal strings: they can be
    larger than a float holds exactly.
    """
    info = call("get_info")
    if not info["synced"]:
        raise RuntimeError(f"not in sync: {info['not_synced_reason']}")
    result = call("get_deposits", min_height=max(0, from_height - 30))
    return [d for d in result["deposits"] if d["finalized"] and d["tag"] is not None]


def withdraw(request_id, destination, amount_atoms):
    """A withdrawal. Save request_id in your database BEFORE calling.

    After a timeout or a restart, call again with the same request_id and the
    same parameters: you get the same withdrawal back, never a second payment.
    """
    return call(
        "transfer", request_id=request_id, destination=destination, amount_atoms=amount_atoms
    )


def withdrawal(request_id):
    return call("get_withdrawal", request_id=request_id)


def main(argv):
    command, args = (argv[0], argv[1:]) if argv else ("", [])
    if command == "address":
        print(deposit_address(args[0]))
    elif command == "deposits":
        for d in finalized_deposits(int(args[0]) if args else 0):
            print(f"credit {d['amount_zka']} to tag {d['tag']} once ({d['deposit_id']})")
    elif command == "withdraw":
        print(withdraw(args[0], args[1], int(args[2])))
    elif command == "withdrawal":
        print(withdrawal(args[0]))
    else:
        print("usage: address <tag> | deposits <from_height> | "
              "withdraw <request_id> <address> <atoms> | withdrawal <request_id>")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (RpcError, RuntimeError, OSError) as error:
        print(error, file=sys.stderr)
        sys.exit(1)
