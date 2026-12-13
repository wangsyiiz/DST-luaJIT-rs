import { readFileSync } from 'node:fs'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  buildSaveModBody,
  modOptionValues,
  normalizeModOptions,
} from '../src/lib/modOptions'
import { ModOptionsList } from '../src/features/saves/ModOptionsList'

const real = JSON.parse(readFileSync(process.argv[2] ?? '/tmp/mod139.json', 'utf8')) as {
  configuration_options?: unknown[]
  mods?: Array<{ options?: unknown[] }>
}
const realOptions = real.configuration_options ?? real.mods?.[0]?.options
if (!realOptions) throw new Error('input has no configuration_options/options')
const mod = {
  id: '1392778117',
  options: realOptions,
  values: { Title: '标题' },
}
const options = normalizeModOptions(mod as never)
const values = modOptionValues(mod as never)
const html = renderToStaticMarkup(
  <ModOptionsList
    prefix="1392778117"
    options={options}
    values={values}
    disabled={false}
    onChange={() => undefined}
  />,
)

const dividers = html.split('data-mod-divider="true"').slice(1)
if (options.length !== 58) throw new Error(`expected 58 options, got ${options.length}`)
if (dividers.length !== 7) throw new Error(`expected 7 dividers, got ${dividers.length}`)
for (const segment of dividers) {
  const block = segment.slice(0, segment.indexOf('</div>'))
  if (/<(input|select)\b/.test(block)) throw new Error(`divider contains input/select: ${block}`)
  if (!block.includes('>Title<')) throw new Error(`divider title missing: ${block}`)
}

let captured: unknown = null
const request = (body: unknown) => {
  captured = body
}
request(buildSaveModBody(options, values, true))
const body = captured as { options?: Record<string, unknown> }
if (!body.options) throw new Error('missing options in captured body')
const dividerKeys = new Set(
  options.filter((option) => option.divider).map((option) => option.key),
)
const leaked = Object.keys(body.options).filter(
  (key) => dividerKeys.has(key),
)
if (leaked.length > 0) throw new Error(`divider key leaked into options: ${leaked.join(',')}`)

console.log(
  JSON.stringify({
    options: options.length,
    dividers: dividers.length,
    submitted: Object.keys(body.options).length,
    dividerKeys: [...dividerKeys],
    dividerTitles: dividers.map(
      (segment) => segment.match(/>([^<>]+)</g)?.find((item) => item !== '><') ?? '',
    ),
  }),
)
