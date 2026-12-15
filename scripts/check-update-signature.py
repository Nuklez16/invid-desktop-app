#!/usr/bin/env python3
"""Checks a Tauri updater signature against the app's public key.

    scripts/check-update-signature.py <file> <file>.sig

The .sig is what `tauri signer sign` writes. A pass means the private key that
signed it is the one every installed copy of Invid Desktop trusts. Signatures
and the public key are public, so nothing secret is read or printed.
"""
import base64, hashlib, json, pathlib, sys
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

if len(sys.argv) != 3:
    sys.exit(__doc__)
target, sig_file = map(pathlib.Path, sys.argv[1:])
root = pathlib.Path(__file__).resolve().parent.parent / 'src-tauri'

def pubkey(conf):
    return json.loads((root / conf).read_text())['plugins']['updater']['pubkey']

keys = {pubkey('tauri.windows.conf.json'), pubkey('tauri.linux.conf.json')}
if len(keys) != 1:
    sys.exit('The Windows and Linux configs have different public keys.')
pub = base64.b64decode(base64.b64decode(keys.pop()).decode().splitlines()[1])
key_id, key = pub[2:10], Ed25519PublicKey.from_public_bytes(pub[10:])

lines = base64.b64decode(sig_file.read_text().strip()).decode().splitlines()
sig = base64.b64decode(lines[1])
alg, sig_id, signature = sig[:2], sig[2:10], sig[10:]
if sig_id != key_id:
    sys.exit(f'WRONG KEY: signed by key {sig_id[::-1].hex().upper()}, the app trusts {key_id[::-1].hex().upper()}.')
message = hashlib.blake2b(target.read_bytes()).digest() if alg == b'ED' else target.read_bytes()
try:
    key.verify(signature, message)
    trusted = lines[2].split(': ', 1)[1].encode()
    key.verify(base64.b64decode(lines[3]), signature + trusted)
except Exception:
    sys.exit('BAD SIGNATURE: the key id matches, but the signature does not fit this file.')
print(f'OK: {target.name} was signed with the key the app trusts ({key_id[::-1].hex().upper()}).')
