#!/usr/bin/env node
/**
 * React Bits registry installer (dev-only).
 *
 *   npm run rb:add -- GlideSelect [--variant TS-TW] [--install]
 *   npm run rb:list
 *   npm run rb:check
 *
 * Vendored files live in src/components/rb/<registry path>. Interaction logic is
 * copied from the registry; only a provenance header is prepended. This tool is
 * intentionally not wired into lint/test-all/CI.
 */
import { createHash } from 'node:crypto'
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'

const ROOT = path.resolve(import.meta.dirname, '..')
const RB_DIR = path.join(ROOT, 'src/components/rb')
const MANIFEST = path.join(RB_DIR, 'manifest.json')
const REGISTRY = 'https://reactbits.dev/r'

function sha256(text) {
  return createHash('sha256').update(text).digest('hex')
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'))
}

function readManifest() {
  return fs.existsSync(MANIFEST) ? readJson(MANIFEST) : { components: {} }
}

function writeManifest(manifest) {
  fs.mkdirSync(RB_DIR, { recursive: true })
  const ordered = {
    components: Object.fromEntries(
      Object.entries(manifest.components).sort(([left], [right]) => left.localeCompare(right)),
    ),
  }
  fs.writeFileSync(MANIFEST, `${JSON.stringify(ordered, null, 2)}\n`)
}

async function fetchJson(url) {
  // Node's fetch does not honor the environment proxy in this workspace; curl does.
  const curl = spawnSync(
    'curl',
    ['-sSL', '--retry', '3', '--retry-all-errors', '--retry-delay', '1', '-m', '120', url],
    { encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 },
  )
  if (curl.status !== 0) {
    throw new Error(`${url} -> curl exit ${curl.status}: ${curl.stderr || 'fetch failed'}`)
  }
  const text = curl.stdout
  let json
  try {
    json = JSON.parse(text)
  } catch (error) {
    throw new Error(`${url} is not valid JSON: ${error.message}`)
  }
  return { json, text, url }
}

function packageName(spec) {
  if (spec.startsWith('@')) {
    const slash = spec.indexOf('/')
    const at = spec.indexOf('@', slash)
    return at > 0 ? spec.slice(0, at) : spec
  }
  const at = spec.indexOf('@')
  return at > 0 ? spec.slice(0, at) : spec
}

function installedPackages() {
  const pkg = readJson(path.join(ROOT, 'package.json'))
  return new Set(
    [...Object.keys(pkg.dependencies ?? {}), ...Object.keys(pkg.devDependencies ?? {})].map(packageName),
  )
}

function stripProvenance(text) {
  return text.replace(/^\/\*\*[\s\S]*?Vendored from React Bits registry:[\s\S]*?\*\/\n/, '')
}

function provenance(item, url, fetchedAt, upstreamSha) {
  return `/**
 * Vendored from React Bits registry: ${item.name}
 * ${url}
 * Fetched ${fetchedAt}; upstream JSON sha256 ${upstreamSha}
 * Interaction logic follows the registry source. Local token/icon adaptations live in wrappers.
 */
`
}

function safePath(filePath) {
  const normalized = path.normalize(filePath).replace(/^(\.\.(\/|\\|$))+/, '')
  if (path.isAbsolute(normalized) || normalized.startsWith('..')) {
    throw new Error(`refusing unsafe registry path: ${filePath}`)
  }
  return normalized
}

function parseArgs(argv) {
  let variant = 'TS-TW'
  let install = false
  const positional = []
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--install') install = true
    else if (arg === '--variant') variant = argv[++index] ?? variant
    else positional.push(arg)
  }
  return { variant, install, positional }
}

async function addItem({ nameOrUrl, variant, install, visited, manifest, allDeps }) {
  const url = nameOrUrl.startsWith('http')
    ? nameOrUrl
    : `${REGISTRY}/${nameOrUrl}-${variant}.json`
  if (visited.has(url)) return
  visited.add(url)

  const item = await fetchJson(url)
  const data = item.json
  if (!data || typeof data !== 'object' || !Array.isArray(data.files)) {
    throw new Error(`${url} has no files[]`)
  }
  const expected = nameOrUrl.startsWith('http') ? null : `${nameOrUrl}-${variant}`
  if (expected && data.name !== expected) {
    throw new Error(`variant mismatch: expected ${expected}, registry returned ${data.name}`)
  }
  if (!nameOrUrl.startsWith('http') && data.name && !data.name.endsWith(`-${variant}`)) {
    throw new Error(`registry item ${data.name} is not variant ${variant}`)
  }

  const baseName = String(data.title || data.name).replace(new RegExp(`-${variant}$`), '')
  const upstreamSha = sha256(item.text)
  const fetchedAt = new Date().toISOString()
  const deps = Array.isArray(data.dependencies) ? data.dependencies : []
  const registryDeps = Array.isArray(data.registryDependencies) ? data.registryDependencies : []
  deps.forEach((dep) => allDeps.add(dep))

  for (const dependency of registryDeps) {
    await addItem({ nameOrUrl: dependency, variant, install, visited, manifest, allDeps })
  }

  const files = []
  for (const file of data.files) {
    if (!file?.path || typeof file.content !== 'string') {
      throw new Error(`${data.name}: file without path/content`)
    }
    const relative = safePath(file.path)
    const destination = path.join(RB_DIR, relative)
    fs.mkdirSync(path.dirname(destination), { recursive: true })
    const content = provenance(data, url, fetchedAt, upstreamSha) + stripProvenance(file.content)
    fs.writeFileSync(destination, content)
    files.push({ path: relative, sha256: sha256(content) })
    console.log(`  write src/components/rb/${relative}`)
  }

  manifest.components[baseName] = {
    variant,
    url,
    sha256: upstreamSha,
    fetchedAt,
    deps,
    registryDeps,
    files,
  }
  console.log(`  ${baseName}: ${data.name} (${files.length} file${files.length === 1 ? '' : 's'})`)
}

async function add(argv) {
  const { variant, install, positional } = parseArgs(argv)
  if (positional.length === 0) {
    console.error('usage: npm run rb:add -- <Name|url> [--variant TS-TW] [--install]')
    process.exit(2)
  }
  const manifest = readManifest()
  const allDeps = new Set()
  const visited = new Set()
  for (const name of positional) {
    console.log(`add ${name} (${variant})`)
    await addItem({ nameOrUrl: name, variant, install, visited, manifest, allDeps })
  }
  writeManifest(manifest)

  const installed = installedPackages()
  const missing = [...allDeps].filter((spec) => !installed.has(packageName(spec)))
  if (missing.length === 0) {
    console.log('npm dependencies: all present')
  } else {
    console.log(`missing npm dependencies: ${missing.join(', ')}`)
    if (install) {
      console.log(`npm install --save ${missing.join(' ')}`)
      const result = spawnSync('npm', ['install', '--save', ...missing], {
        cwd: ROOT,
        stdio: 'inherit',
      })
      if (result.status !== 0) throw new Error('npm install failed')
    }
  }
  console.log(`manifest: ${path.relative(ROOT, MANIFEST)}`)
}

function list() {
  const manifest = readManifest()
  const entries = Object.entries(manifest.components)
  if (entries.length === 0) {
    console.log('no vendored components')
    return
  }
  for (const [name, item] of entries) {
    console.log(
      `${name}\t${item.variant}\t${item.fetchedAt}\t${item.deps?.join(', ') || '—'}\t${item.url}`,
    )
  }
}

async function check() {
  const manifest = readManifest()
  let drift = false
  for (const [name, item] of Object.entries(manifest.components)) {
    const upstream = await fetchJson(item.url)
    const upstreamSha = sha256(upstream.text)
    if (upstreamSha !== item.sha256) {
      drift = true
      console.log(`${name}: upstream changed (${item.sha256.slice(0, 12)} -> ${upstreamSha.slice(0, 12)})`)
    }
    for (const file of item.files ?? []) {
      const local = path.join(RB_DIR, file.path)
      if (!fs.existsSync(local)) {
        drift = true
        console.log(`${name}/${file.path}: missing locally`)
        continue
      }
      const localSha = sha256(fs.readFileSync(local, 'utf8'))
      if (localSha !== file.sha256) {
        drift = true
        console.log(`${name}/${file.path}: local file modified since install`)
      }
    }
    if (upstreamSha === item.sha256 && (item.files ?? []).every((file) => {
      const local = path.join(RB_DIR, file.path)
      return fs.existsSync(local) && sha256(fs.readFileSync(local, 'utf8')) === file.sha256
    })) {
      console.log(`${name}: ok`)
    }
  }
  if (drift) process.exitCode = 1
}

const [command, ...rest] = process.argv.slice(2)
if (command === 'list') list()
else if (command === 'check') await check()
else if (command) await add([command, ...rest])
else {
  console.error('usage: rb-add.mjs <Name|list|check> [--variant TS-TW] [--install]')
  process.exit(2)
}
