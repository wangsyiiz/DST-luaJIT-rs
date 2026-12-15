import { HashRouter, Navigate, Route, Routes } from 'react-router-dom'
import { AppShell } from './AppShell'
import { ModDevPage } from '../pages/ModDevPage'
import { ModDevEditorPage } from '../pages/ModDevEditorPage'
import { MonitorPage } from '../pages/MonitorPage'
import { ModsPage } from '../pages/ModsPage'
import { PluginsPage } from '../pages/PluginsPage'
import { SavesPage } from '../pages/SavesPage'
import { SchedulesPage } from '../pages/SchedulesPage'
import { SettingsPage } from '../pages/SettingsPage'

/**
 * HashRouter：`dstjit serve --static-dir` 只托管静态文件、没有 SPA fallback，
 * 深链接（/mods）若用 BrowserRouter 刷新会 404。`#/mods` 始终回到 index.html。
 */
export function AppRouter() {
  return (
    <HashRouter>
      <Routes>
        <Route element={<AppShell />}>
          <Route index element={<MonitorPage />} />
          <Route path="control" element={<Navigate to="/" replace />} />
          <Route path="mods" element={<ModsPage />} />
          <Route path="dev" element={<ModDevPage />} />
          <Route path="dev/project/:folder" element={<ModDevEditorPage />} />
          <Route path="saves" element={<SavesPage />} />
          <Route path="schedules" element={<SchedulesPage />} />
          <Route path="plugins" element={<PluginsPage />} />
          <Route path="settings" element={<SettingsPage />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Route>
      </Routes>
    </HashRouter>
  )
}
