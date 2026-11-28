import './index.css'

import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MotionConfig } from 'motion/react'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { createHashRouter, Navigate, RouterProvider } from 'react-router'

import { AppShell } from '@/components/app-shell'
import { RouteError } from '@/components/route-error'
import { Toaster } from '@/components/ui/sonner'
import { TooltipProvider } from '@/components/ui/tooltip'
import { ApiError } from '@/lib/api'
import { ProjectProvider } from '@/lib/project'
import { ThemeProvider } from '@/lib/theme'
import { BranchPage } from '@/pages/branch'
import { CodePage } from '@/pages/code'
import { DecisionsPage } from '@/pages/decisions'
import { KnowledgePage } from '@/pages/knowledge'
import { ReviewPage } from '@/pages/review'
import { SearchPage } from '@/pages/search'
import { SessionsPage } from '@/pages/sessions'
import { SettingsPage } from '@/pages/settings'
import { StatusPage } from '@/pages/status'
import { SymbolPage } from '@/pages/symbol'
import { TaskPage, TasksPage } from '@/pages/tasks'

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      refetchOnWindowFocus: false,
      // Sin token no tiene sentido reintentar.
      retry: (count, error) => !(error instanceof ApiError && error.status < 500) && count < 2,
    },
  },
})

// Rutas en el fragmento (#/decisiones): el servidor solo sirve una página.
const router = createHashRouter([
  {
    path: '/',
    element: <AppShell />,
    errorElement: <RouteError />,
    children: [
      // Lo primero es lo que queda por revisar: las tareas que se van a mergear.
      { index: true, element: <Navigate to="/tareas" replace /> },
      { path: 'tareas', element: <TasksPage /> },
      { path: 'tareas/:key', element: <TaskPage /> },
      { path: 'buscar', element: <SearchPage /> },
      { path: 'decisiones', element: <DecisionsPage /> },
      { path: 'conocimiento', element: <KnowledgePage /> },
      { path: 'simbolo', element: <SymbolPage /> },
      { path: 'codigo', element: <CodePage /> },
      { path: 'sesiones', element: <SessionsPage /> },
      { path: 'sesiones/:session', element: <ReviewPage /> },
      { path: 'rama', element: <BranchPage /> },
      { path: 'estado', element: <StatusPage /> },
      { path: 'ajustes', element: <SettingsPage /> },
    ],
  },
])

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <ThemeProvider>
      <ProjectProvider>
        <QueryClientProvider client={queryClient}>
          <TooltipProvider delayDuration={300}>
            {/* Las animaciones de motion respetan «reducir movimiento» del sistema. */}
            <MotionConfig reducedMotion="user">
              <RouterProvider router={router} />
            </MotionConfig>
            <Toaster richColors position="bottom-right" offset={{ bottom: 76 }} />
          </TooltipProvider>
        </QueryClientProvider>
      </ProjectProvider>
    </ThemeProvider>
  </StrictMode>,
)
