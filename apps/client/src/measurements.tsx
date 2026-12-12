import { useMemo, useState, type KeyboardEvent, type PointerEvent } from 'react'
import type { NumericTable } from './schema'
import './measurements.css'

const edge = { left: 66, right: 338, top: 12, bottom: 162, width: 352, height: 192 }
function scale(values: number[], start: number, end: number) {
  const min = Math.min(...values)
  const max = Math.max(...values)
  const position = (x: number) =>
    max === min ? (start + end) / 2 : start + ((x - min) / (max - min)) * (end - start)
  const tick = (value: number) => {
    const plain = String(Number(value.toPrecision(4)))
    return plain.length <= 6 ? plain : value.toExponential(1).replace('.0e', 'e').replace('e+', 'e')
  }
  return { position, min, max, tick }
}

function curve(table: NumericTable, series: number) {
  const horizontal = table.rows.map((row) => Number(row[0]))
  const vertical = table.rows.map((row) => Number(row[series]))
  const x = scale(horizontal, edge.left, edge.right)
  const y = scale(vertical, edge.bottom, edge.top)
  const line = horizontal.every((v, i) => i === 0 || horizontal[i - 1] < v)
  const points = horizontal.map((v, i) => ({ x: x.position(v), y: y.position(vertical[i]) }))
  const path = points
    .map(({ x, y }, i) => (i === 0 ? 'M' : 'L') + x.toFixed(2) + ' ' + y.toFixed(2))
    .join(' ')
  return { x, y, line, points, path }
}

// The drawing can be approximate. Always read values back from the original
// decimal cells, never from the SVG or a calculation in floating point.
export function Measurements({ table }: { table: NumericTable }) {
  const [series, pick] = useState(1)
  const [index, point] = useState(table.rows.length - 1)
  const { x, y, line, points, path } = useMemo(() => curve(table, series), [table, series])
  const row = table.rows[index]
  const current = points[index]
  const readout = table.headers[0] + ' ' + row[0] + '，' + table.headers[series] + ' ' + row[series]
  const select = (event: PointerEvent<SVGSVGElement>) => {
    const rect = event.currentTarget.getBoundingClientRect()
    const a = ((event.clientX - rect.left) / rect.width) * edge.width
    const b = ((event.clientY - rect.top) / rect.height) * edge.height
    let delta = Infinity,
      choice = 0
    points.forEach(({ x, y }, i) => {
      const diff = (x - a) ** 2 + (line ? 0 : (y - b) ** 2)
      if (diff < delta) {
        delta = diff
        choice = i
      }
    })
    point(choice)
  }
  const key = (event: KeyboardEvent<SVGSVGElement>) => {
    let next = index
    switch (event.key) {
      case 'Home':
        next = 0
        break
      case 'End':
        next = points.length - 1
        break
      case 'ArrowUp':
      case 'ArrowRight':
        next++
        break
      case 'ArrowDown':
      case 'ArrowLeft':
        next--
        break
      default:
        return
    }
    event.preventDefault()
    point(Math.max(0, Math.min(points.length - 1, next)))
  }
  const ticks = y.min === y.max ? [y.min] : [y.max, (y.max + y.min) / 2, y.min]
  const labels = ticks.map(y.tick)
  const condensed = new Set(labels).size !== ticks.length || labels.some((t) => t.length > 6)
  return (
    <figure className="measurements">
      <figcaption>
        {table.headers.length > 2 ? (
          <select aria-label="纵轴" value={series} onChange={(e) => pick(+e.target.value)}>
            {table.headers.slice(1).map((h, i) => (
              <option key={h} value={i + 1}>
                {h}
              </option>
            ))}
          </select>
        ) : (
          <strong>{table.headers[series]}</strong>
        )}
        <small>
          {line ? '折线' : '散点'} · {points.length} 行
        </small>
      </figcaption>
      <svg
        viewBox="0 0 352 192"
        role="slider"
        aria-label={'查看数据点 · ' + table.headers[series]}
        aria-valuemin={1}
        aria-valuemax={points.length}
        aria-valuenow={index + 1}
        aria-valuetext={readout}
        tabIndex={0}
        onKeyDown={key}
        onPointerDown={select}
        onPointerMove={(e) => {
          if (e.isPrimary && (e.buttons || e.pointerType === 'mouse')) select(e)
        }}
      >
        {ticks.map((value, i) => (
          <g key={i}>
            <line
              x1={edge.left}
              y1={y.position(value)}
              x2={edge.right}
              y2={y.position(value)}
              className="grid"
            />
            <text x={edge.left - 9} y={y.position(value) + 5} textAnchor="end">
              {condensed ? (i === 0 ? '最大' : i === ticks.length - 1 ? '最小' : '') : labels[i]}
            </text>
          </g>
        ))}
        {x.min === x.max ? (
          <text x={(edge.left + edge.right) / 2} y={185} textAnchor="middle">
            {x.tick(x.min)}
          </text>
        ) : (
          <>
            <text x={edge.left} y={185}>
              {x.tick(x.min) === x.tick(x.max) ? '最小' : x.tick(x.min)}
            </text>
            <text x={edge.right} y={185} textAnchor="end">
              {x.tick(x.min) === x.tick(x.max) ? '最大' : x.tick(x.max)}
            </text>
          </>
        )}
        <path
          d={'M' + current.x + ' ' + edge.top + 'V' + edge.bottom}
          strokeDasharray="3 4"
          stroke="#7da69e"
        />
        {line && <path d={path} className="curve" />}
        {(!line || points.length <= 28) &&
          points.map(({ x, y }, i) => (
            <circle key={i} cx={x} cy={y} r={points.length < 70 ? 3 : 1.6} fill="var(--accent)" />
          ))}
        <circle cx={current.x} cy={current.y} r={6} className="selected" />
      </svg>
      <div className="data-readout">
        <span>
          {table.headers[0]} <b>{row[0]}</b>
        </span>
        <span>
          {table.headers[series]} <b>{row[series]}</b>
        </span>
      </div>
    </figure>
  )
}
