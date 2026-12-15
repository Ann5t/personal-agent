// Verify an official personal-agent release using only the public key in this repository.
// Never accepts or reads a private signing key.
import { readFileSync } from 'node:fs'
import { createHash, createPublicKey, verify } from 'node:crypto'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const folder = resolve(process.argv[2])
const version = process.argv[3]
if (!/^\d+\.\d+\.\d+$/.test(version || '')) throw Error('Expected version argument e.g. 0.16.15')
const required = [
  'android.apk', 'windows-x64.exe', 'windows-arm64.zip', 'windows-x64-setup.exe',
  'windows-arm64-setup.exe', 'linux-x64.tar.gz', 'linux-arm64.tar.gz',
  'linux-x64.run', 'linux-arm64.run', 'LICENSE', 'THIRD-PARTY.txt',
] .map((s) => s === 'LICENSE' || s === 'THIRD-PARTY.txt' ? s : 'personal-agent-' + version + '-' + s)
const manifest = readFileSync(join(folder, 'SHA256SUMS.txt'))
const names = new Set()
for (const line of manifest.toString('utf8').trimEnd().split('\n')) {
  const match = /^([a-f0-9]{64})  ([A-Za-z0-9_.-]+)$/.exec(line)
  if (!match || names.has(match[2])) throw Error('Invalid manifest entry')
  const [, digest, file] = match
  if (!['THIRD-PARTY.txt', 'LICENSE'].includes(file) && !file.startsWith('personal-agent-' + version + '-')) throw Error('Unexpected release file ' + file)
  const actual = createHash('sha256').update(readFileSync(join(folder, file))).digest('hex')
  if (actual !== digest) throw Error(file + ' hash mismatch')
  names.add(file)
}
for (const name of required) if (!names.has(name)) throw Error('Missing required asset ' + name)
if (names.size !== required.length) throw Error('Unexpected asset count in manifest: ' + names.size)
const publicJwk = readFileSync(fileURLToPath(new URL('./release-key.txt', import.meta.url)), 'utf8').trim()
const publicKey = createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x: publicJwk }, format: 'jwk' })
const message = Buffer.concat([Buffer.from('personal-agent-sums-v1\n'), manifest])
const signature = Buffer.from(readFileSync(join(folder, 'SHA256SUMS.sig'), 'utf8').trim(), 'base64url')
if (!verify(null, message, publicKey, signature)) throw Error('Release signature is invalid for the repository public key')
console.log('OK: release ' + version + ' signature and ' + names.size + ' SHA-256 hashes verified using the public key only')
