import { useRef, useState, type PointerEvent } from 'react'
import { Maximize2, Minimize2, ZoomIn, ZoomOut } from 'lucide-react'
import type { Command, Frame, Point } from './use-live'
import { Icon } from './primitives'

function point(e: PointerEvent<HTMLImageElement>, image: Frame): Point {
  const bounds = e.currentTarget.getBoundingClientRect()
  const x = Math.max(
    0,
    Math.min(image.width - 1, Math.floor(((e.clientX - bounds.left) * image.width) / bounds.width)),
  )
  const y = Math.max(
    0,
    Math.min(
      image.height - 1,
      Math.floor(((e.clientY - bounds.top) * image.height) / bounds.height),
    ),
  )
  return { x, y }
}

type Origin = Point & { px: number; py: number; id: number; right: boolean; time: number }

export function LiveFrame({
  frame,
  empty,
  send,
  control,
  working,
  target,
  full,
  expand,
}: {
  empty: boolean
  frame: Frame
  send: (op: Command) => void
  control: boolean
  working: boolean
  target?: Point
  full: boolean
  expand: () => void
}) {
  const [mode, pick] = useState<'click' | 'double' | 'drag' | 'right' | 'move' | 'pan'>('click')
  const [zoom, scale] = useState(1)
  const start = useRef<Origin | undefined>(undefined)
  const wheel = useRef(0)
  const active = control && !working && mode !== 'pan'
  const down = (e: PointerEvent<HTMLImageElement>) => {
    if (!e.isPrimary || !active) {
      start.current = undefined
      return
    }
    e.preventDefault()
    e.currentTarget.setPointerCapture(e.pointerId)
    start.current = {
      ...point(e, frame),
      id: e.pointerId,
      px: e.clientX,
      py: e.clientY,
      time: Date.now(),
      right: e.button === 2,
    }
  }
  const up = (e: PointerEvent<HTMLImageElement>) => {
    const init = start.current
    start.current = undefined
    if (!init || !active || e.pointerId !== init.id) return
    const { x, y } = point(e, frame)
    const moved = Math.hypot(e.clientX - init.px, e.clientY - init.py) > 6
    if (mode === 'drag') {
      if (moved) send({ action: 'drag', x: init.x, y: init.y, to_x: x, to_y: y })
    } else if (moved) {
      if (Math.abs(y - init.y) > 5 && Math.abs(y - init.y) > Math.abs(x - init.x))
        send({
          action: 'scroll',
          x: init.x,
          y: init.y,
          dy: Math.max(-1000, Math.min(1000, init.y - y)),
        })
    } else if (mode === 'move') send({ action: 'move', x, y })
    else {
      const right = init.right || mode === 'right' || Date.now() - init.time >= 650
      send({ action: 'click', x, y, right, double: !right && mode === 'double' })
    }
    if (mode !== 'click') pick('click')
  }
  const adjust = () => {
    const next = zoom === 1 ? 2 : 1
    scale(next)
    pick(next === 2 ? 'pan' : 'click')
  }
  return (
    <>
      <div className="live-canvas" data-no-swipe="">
        <div
          className="live-picture"
          style={{ width: zoom * 100 + '%', maxWidth: frame.width * zoom }}
        >
          <img
            draggable={false}
            src={'data:image/jpeg;base64,' + frame.image}
            alt="独立窗口的实时画面"
            style={{
              touchAction: control && mode !== 'pan' ? 'none' : 'auto',
              cursor: control && mode !== 'pan' ? 'crosshair' : 'default',
            }}
            onPointerDown={down}
            onPointerUp={up}
            onPointerCancel={() => {
              start.current = undefined
            }}
            onContextMenu={(e) => e.preventDefault()}
            onWheel={(e) => {
              if (!active || Math.abs(e.deltaY) < 1 || Date.now() - wheel.current < 400) return
              const b = e.currentTarget.getBoundingClientRect()
              const dy =
                Math.sign(e.deltaY) *
                Math.max(60, Math.min(800, Math.round(Math.abs(e.deltaY) * 2)))
              wheel.current = Date.now()
              send({
                action: 'scroll',
                x: Math.floor(((e.clientX - b.left) * frame.width) / b.width),
                y: Math.floor(((e.clientY - b.top) * frame.height) / b.height),
                dy,
              })
            }}
          />
          {empty && (
            <div className="live-blank">
              <span>空白页</span>
              <small>{control ? '从上方输入网址' : '接管后可以输入网址'}</small>
            </div>
          )}
          {target && (
            <i
              className="live-target"
              aria-label="建议位置"
              style={{
                left: (target.x / frame.width) * 100 + '%',
                top: (target.y / frame.height) * 100 + '%',
              }}
            />
          )}
        </div>
      </div>
      <div className="live-bar live-image-tools">
        <div>
          {control ? (
            <select
              aria-label="画面操作"
              value={mode}
              onChange={(e) => pick(e.target.value as typeof mode)}
            >
              <option value="click">点按 / 滑动</option>
              <option value="pan">查看画面</option>
              <option value="double">双击一次</option>
              <option value="right">右键一次</option>
              <option value="move">移动指针</option>
              <option value="drag">拖动一次</option>
            </select>
          ) : (
            <span className="hint">正在旁观</span>
          )}
        </div>
        {working && <span className="hint">执行中</span>}
        <Icon label={zoom === 1 ? '放大画面' : '还原画面'} onClick={adjust}>
          {zoom === 1 ? <ZoomIn /> : <ZoomOut />}
        </Icon>
        <Icon label={full ? '收起画面' : '展开画面'} onClick={expand}>
          {full ? <Minimize2 /> : <Maximize2 />}
        </Icon>
      </div>
    </>
  )
}
