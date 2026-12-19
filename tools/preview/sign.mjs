// Sign the preview payload list separately from the download hashes. The latter
// also cover both this list and its signature, and are added at publication.
import { createPrivateKey, createPublicKey, sign } from 'node:crypto'
import { readFileSync, writeFileSync, readdirSync } from 'node:fs'
import { basename, join, resolve } from 'node:path'
import { hash, publicKey, listName, signatureName, manifest, names, signedList, signedRun } from './format.mjs'

const folder = resolve(process.argv[2])
const version = basename(folder)
const files = names(version)
const installer = files.find(f => f.endsWith('.run'))
const expected = files.filter(f => f !== installer)
if (JSON.stringify(readdirSync(folder).sort()) !== JSON.stringify(expected)) {
  throw Error('Use a clean staging directory with all preview packages')
}
const key = createPrivateKey(readFileSync(process.env.PA_SIGNING_PATH))
if (!publicKey.equals(createPublicKey(key))) throw Error('Unknown release signer')

const payload = readFileSync(process.argv[3])
const template = readFileSync(new URL('./linux-header.sh', import.meta.url), 'utf8').replaceAll('\r\n', '\n')
const shell = template.replace('__SIZE__', String(payload.length)).replace('__HASH__', hash(payload))
const bytes = Buffer.concat([Buffer.from(shell.trimEnd() + '\n'), payload])
const sig = sign(null, signedRun(version, bytes), key).toString('base64url')
writeFileSync(join(folder, installer), Buffer.concat([
  Buffer.from('#!/bin/sh\n# PA1 ' + version + ' x64 ' + sig + '\n'), bytes
]), { mode: 0o755, flag: 'wx' })
const data = manifest(folder, files)
writeFileSync(join(folder, listName), data, { flag: 'wx' })
writeFileSync(join(folder, signatureName), sign(null, signedList(data), key).toString('base64url') + '\n', { flag: 'wx' })
console.log('Signed', version, files.length, 'files and the Linux installer')
