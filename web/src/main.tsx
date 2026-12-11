import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { QueryClientProvider } from '@tanstack/react-query'
import './index.css'
import { ErrorBoundary } from './app/ErrorBoundary'
import { EffectsProvider } from './app/effects'
import { CursorFxProvider } from './app/cursorFx'
import { queryClient } from './app/queryClient'
import { AppRouter } from './app/routes'
import { ThemeProvider } from './app/theme'
import { ToastHost } from './components/ui/ToastHost'

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <ErrorBoundary>
      <QueryClientProvider client={queryClient}>
        <ThemeProvider>
          <EffectsProvider>
            <CursorFxProvider>
              <AppRouter />
              <ToastHost />
            </CursorFxProvider>
          </EffectsProvider>
        </ThemeProvider>
      </QueryClientProvider>
    </ErrorBoundary>
  </StrictMode>,
)
