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
if (realOptions.length !== 58) throw new Error(`expected 58 raw options, got ${realOptions.length}`)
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
// 58 条原始条目里有 7 条空 label 的 Title 被完全跳过，归一化后剩 43 字段 + 8 分隔线。
if (options.length !== 51) throw new Error(`expected 51 normalized options, got ${options.length}`)
if (dividers.length !== 8) throw new Error(`expected 8 dividers, got ${dividers.length}`)

const editable = options.filter((option) => !option.divider)
if (editable.length !== 43) throw new Error(`expected 43 editable fields, got ${editable.length}`)

const expectedTitles = [
  '特殊设置',
  '花香四溢',
  '美味佳肴',
  '尘市蜃楼',
  '丰饶传说',
  '电闪雷鸣',
  '祈雨祭',
  '黯涌',
]
const titledDividers = options.filter((option) => option.divider && option.title !== '')
const blankDividers = options.filter((option) => option.divider && option.title === '')
if (titledDividers.length !== 8) throw new Error(`expected 8 titled dividers, got ${titledDividers.length}`)
if (blankDividers.length !== 0) throw new Error(`expected 0 blank dividers, got ${blankDividers.length}`)
if (titledDividers.map((option) => option.title).join('|') !== expectedTitles.join('|')) {
  throw new Error(`unexpected divider titles: ${titledDividers.map((option) => option.title).join('|')}`)
}
for (const segment of dividers) {
  const block = segment.slice(0, segment.indexOf('</div>'))
  if (/<(input|select)\b/.test(block)) throw new Error(`divider contains input/select: ${block}`)
  if (block.includes('>Title<')) throw new Error(`divider still titled Title: ${block}`)
}
for (const title of expectedTitles) {
  if (!html.includes(`>${title}<`)) throw new Error(`rendered divider title missing: ${title}`)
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
  (key) => dividerKeys.has(key) || key === 'Title' || key.startsWith('__divider_'),
)
if (leaked.length > 0) throw new Error(`divider key leaked into options: ${leaked.join(',')}`)
if (Object.keys(body.options).length !== 43) {
  throw new Error(`expected 43 submitted options, got ${Object.keys(body.options).length}`)
}

// 通用占位：非 Title 名字下，单条 {description:"", data:""} + default=="" 有 label 也识别为
// 带标题分隔线；没有 label 的通用占位与空 label 的 Title 一样直接跳过。
const generic = normalizeModOptions({
  id: 'generic',
  options: [
    { name: 'Section', label: '分组', default: '', options: [{ description: '', data: '' }] },
    { name: 'Section', label: '', default: '', options: [{ description: '', data: '' }] },
    { name: 'Real', label: '字段', default: '', options: [{ description: 'A', data: 'a' }] },
  ],
} as never)
if (generic.length !== 2) throw new Error(`expected generic placeholder skip, got ${generic.length}`)
if (!generic[0].divider || generic[0].title !== '分组') throw new Error('generic titled divider failed')
if (generic[1].divider || generic[1].key !== 'Real') throw new Error('generic blank placeholder not skipped')

console.log(
  JSON.stringify({
    rawOptions: realOptions.length,
    options: options.length,
    editable: editable.length,
    dividers: dividers.length,
    titledDividers: titledDividers.map((option) => option.title),
    blankDividers: blankDividers.length,
    dividerTitledTitle: html.includes('>Title<'),
    submitted: Object.keys(body.options).length,
    dividerKeys: [...dividerKeys],
    generic: generic.map((option) => ({ key: option.key, divider: option.divider, title: option.title })),
  }),
)
