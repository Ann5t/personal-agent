// Shared on-disk format. Verification only needs the repository public key.
import { createHash, createPublicKey } from 'node:crypto'
import { readFileSync, lstatSync } from 'node:fs'
import { join } from 'node:path'

const publicJwk = readFileSync(new URL('../release-key.txt', import.meta.url), 'utf8').trim()
export const publicKey = createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x: publicJwk }, format: 'jwk' })
export const hash = (bytes, encoding = 'hex') => createHash('sha256').update(bytes).digest(encoding)
export const listName = 'PREVIEW-MANIFEST.txt'
export const signatureName = 'PREVIEW-MANIFEST.sig'
export const sumsName = 'SHA256SUMS.txt'

export function names(version) {
  if (!/^\d+\.\d+\.\d+-preview\.\d+$/.test(version)) throw Error('Expected version number with preview suffix')
  const base = 'personal-agent-' + version + '-'
  const files = ['android.apk', 'linux-x64.run', 'windows-x64.zip', 'server-linux-x64.tar.gz', 'client-dependencies.zip']
  if (!/^0\.17\.0-preview\.[1-8]$/.test(version)) files.push('browser-clip.zip')
  return files.map(file => base + file).concat(['LICENSE', 'COPYING', 'THIRD-PARTY.txt']).sort()
}

export function manifest(folder, files) {
  return Buffer.from([...files].sort().map(file => {
    const path = join(folder, file)
    const stat = lstatSync(path)
    if (!stat.isFile() || stat.size < 1) throw Error('Missing regular file ' + file)
    return hash(readFileSync(path)) + '  ' + file + '\n'
  }).join(''))
}

export const signedList = data => Buffer.concat([Buffer.from('personal-agent-sums-v1\n'), data])
export const signedRun = (version, bytes) =>
  Buffer.from(['personal-agent-linux-v1', version, 'x64', hash(bytes, 'base64url')].join('\n'))
