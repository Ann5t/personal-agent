// Offline, public-key-only verification of both staged and published previews.
import { readFileSync, readdirSync } from 'node:fs'
import { verify } from 'node:crypto'
import { join, resolve } from 'node:path'
import { publicKey, listName, signatureName, sumsName, manifest, names, signedList, signedRun } from './format.mjs'

const folder = resolve(process.argv[2])
const version = process.argv[3]
const staged = process.argv[4] === '--staged'
const files = names(version)
const read = file => readFileSync(join(folder, file))
const supplied = [...files, listName, signatureName]
const expected = staged ? supplied : [...supplied, sumsName]
if (JSON.stringify(readdirSync(folder).sort()) !== JSON.stringify(expected.sort())) {
  throw Error('Check the exact release file list in a separate folder')
}
const data = read(listName)
const signature = read(signatureName).toString('ascii').trim()
if (!verify(null, signedList(data), publicKey, Buffer.from(signature, 'base64url'))) throw Error('Invalid signed manifest')
if (!data.equals(manifest(folder, files))) throw Error('Preview package mismatch')
if (!staged && !read(sumsName).equals(manifest(folder, supplied))) throw Error('Invalid download checksums')
const run = read(files.find(name => name.endsWith('.run')))
const end = run.indexOf(10, 10)
const prefix = '#!/bin/sh\n# PA1 ' + version + ' x64 '
const header = run.subarray(0, end).toString('utf8')
if (end < 0 || !header.startsWith(prefix) ||
    !verify(null, signedRun(version, run.subarray(end + 1)), publicKey, Buffer.from(header.slice(prefix.length), 'base64url'))) {
  throw Error('Invalid Linux installer signature')
}
console.log('Verified preview', version, files.length, 'files and the Linux installer')
