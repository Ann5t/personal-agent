import { useRef, useState } from 'react'
import { Camera, File, Image as Photo, Plus, Upload } from 'lucide-react'
import { Icon, Row, Sheet } from './primitives'
import { useSession } from './workspace'
import { createPortal } from 'react-dom'

export function FileSelect({
  onFiles,
  label = '添加附件',
  kind = 'add',
}: {
  onFiles: (files: File[]) => void
  label?: string
  kind?: 'add' | 'upload' | 'replace'
}) {
  const ref = useRef<HTMLInputElement>(null)
  const { info } = useSession()
  const [menu, toggle] = useState(false)
  const select = (type: 'album' | 'file' | 'camera') => {
    const input = ref.current!
    input.value = ''
    input.multiple = kind !== 'replace' && type !== 'camera'
    if (type === 'file') input.removeAttribute('accept')
    else input.accept = 'image/*'
    if (type === 'camera') input.setAttribute('capture', 'environment')
    else input.removeAttribute('capture')
    toggle(false)
    input.click()
  }
  const open = () => (info.platform === 'android' ? toggle(true) : select('file'))
  return (
    <>
      <input
        ref={ref}
        type="file"
        tabIndex={-1}
        hidden
        aria-label={label + '文件'}
        onChange={(e) => {
          const files = Array.from(e.currentTarget.files || [])
          if (files.length) onFiles(files)
        }}
      />
      {kind === 'add' ? (
        <Icon label={label} className="add-file" onClick={open}>
          <Plus />
        </Icon>
      ) : (
        <button type="button" className="quiet" onClick={open}>
          <Upload />
          {label}
        </button>
      )}
      {menu &&
        createPortal(
          <div className="file-options" data-phone-menu>
            <Sheet area="popup" close={() => toggle(false)}>
              <div className="panel-scroll">
                <Row icon={<File />} onClick={() => select('file')}>
                  文件
                </Row>
                <Row icon={<Photo />} onClick={() => select('album')}>
                  相册
                </Row>
                <Row icon={<Camera />} onClick={() => select('camera')}>
                  拍照
                </Row>
                <button data-menu-cancel className="subtle wide" onClick={() => toggle(false)}>
                  取消
                </button>
              </div>
            </Sheet>
          </div>,
          document.body,
        )}
    </>
  )
}
