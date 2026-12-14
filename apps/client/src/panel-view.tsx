import { SaveCopy } from './save-copy'
import { FormulaPanel } from './formula-panel'
import { Skills } from './skills'
import { ImportFolder } from './folder-input'
import { Reminders, ReminderView } from './reminders'
import { MemoryList, Remember } from './memory'
import {
  ServiceAccess,
  ExportConversation,
  SpaceSettings,
  Instructions,
  RemoveSpace,
  RemovedSpaces,
} from './space-options'
import { EditQuestion } from './revisit'
import { Review } from './review'
import type { Panel } from './schema'
import { NoteEditor, Excerpt } from './notes'
import { Connect, Settings } from './models'
import { Transfer } from './backup'
import { SpaceMenu, Move, SearchPanel, ArchiveList } from './navigation'
import { WebSource } from './web-sources'
import { Permission } from './evidence'
import { AnswerDetail } from './answer-detail'
import { Detail } from './messages'
import { Inbox, InboxSettings } from './inbox'
import { NoticeFile } from './notice-file'
import { GoalView, Ongoing } from './goals'
import { CreateLocal } from './start'
import { FileView, Files, HistoryView } from './files'
import { RecentlyDeleted } from './trash'
import { LiveList, SetupWindows } from './live-list'
import { DeviceScreen } from './live-screen'
import { AllowPreview, PagePreview } from './preview'
import { Devices } from './devices'
import { RunView, ManualRun } from './runs'
import { ResultReview } from './run-data'

export default function View({
  page,
  previous,
  visible,
}: {
  page: Panel
  previous: boolean
  visible: boolean
}) {
  switch (page.view) {
    case 'copyFile':
      return <SaveCopy file={page.file} />
    case 'formula':
      return <FormulaPanel value={page.value} />
    case 'live':
      return <LiveList previous={previous} device={page.device} visible={visible} />
    case 'screen':
      return <DeviceScreen key={page.session} {...page} visible={visible} />
    case 'windowsSetup':
      return <SetupWindows />
    case 'reminders':
      return <Reminders previous={previous} />
    case 'reminder':
      return <ReminderView {...page} previous={previous} />
    case 'skills':
      return <Skills {...page} previous={previous} visible={visible} />
    case 'memories':
      return <MemoryList space={page.space} visible={visible} />
    case 'remember':
      return <Remember {...page} />
    case 'preview':
      return <PagePreview source={page.source} visible={visible} previous={previous} />
    case 'allowPreview':
      return <AllowPreview />
    case 'reviewResult':
      return <ResultReview id={page.id} base={page.base} />
    case 'review':
      return <Review {...page} previous={previous} />
    case 'note':
      return <NoteEditor {...page} previous={previous} />
    case 'quote':
      return <Excerpt {...page} previous={previous} />
    case 'inbox':
      return (
        <Inbox
          focus={page.focus}
          before={page.before}
          archived={!!page.archived}
          visible={visible}
          previous={previous}
        />
      )
    case 'inboxSettings':
      return <InboxSettings previous={previous} />
    case 'noticeFile':
      return <NoticeFile {...page} previous={previous} />
    case 'goal':
      return <GoalView {...page} previous={previous} />
    case 'ongoing':
      return <Ongoing {...page} previous={previous} />
    case 'progress':
      return <RunView id={page.id} previous={previous} />
    case 'runCode':
      return <ManualRun code={page.code} message={page.message} />
    case 'backup':
      return <Transfer exporting={page.exporting} />
    case 'settings':
      return <Settings previous={previous} initial={page.tab} />
    case 'createLocal':
      return <CreateLocal />
    case 'devices':
      return <Devices standalone />
    case 'webSource':
      return <WebSource service={page.service} previous={previous} />
    case 'connect':
      return <Connect service={page.service} previous={previous} />
    case 'title':
    case 'create':
      return (
        <SpaceMenu
          id={page.view === 'title' ? page.id : undefined}
          create={page.view === 'create'}
        />
      )
    case 'archive':
      return <ArchiveList />
    case 'move':
      return <Move id={page.id} />
    case 'spaceSettings':
      return <SpaceSettings id={page.id} />
    case 'serviceAccess':
      return <ServiceAccess id={page.item.id} />
    case 'exportConversation':
      return <ExportConversation item={page.item} />
    case 'instructions':
      return <Instructions item={page.item} />
    case 'removeSpace':
      return <RemoveSpace item={page.item} />
    case 'removedSpaces':
      return <RemovedSpaces />
    case 'importFolder':
      return <ImportFolder {...page} previous={previous} />
    case 'files':
      return <Files global={page.global} previous={previous} />
    case 'trash':
      return <RecentlyDeleted space={page.space} />
    case 'file':
      return (
        <FileView
          visible={visible}
          id={page.id}
          version={page.version}
          initial={page.page ?? 0}
          second={page.second}
          previous={previous}
        />
      )
    case 'history':
      return <HistoryView doc={page.doc} />
    case 'search':
      return <SearchPanel global={page.global} initial={page.query} />
    case 'revise':
      return <EditQuestion {...page} previous={previous} />
    case 'evidence':
      return <AnswerDetail message={page.message} previous={previous} />
    case 'message':
      return <Detail message={page.message} previous={previous} />
    case 'permission':
      return <Permission choice={page.choice} worker={page.worker} proceed={page.proceed} />
  }
}
