import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import '@fontsource/inter/latin-400.css'
import '@fontsource/inter/latin-500.css'
import '@fontsource/inter/latin-600.css'
import '@fontsource/noto-sans-sc/400.css'
import '@fontsource/noto-sans-sc/500.css'
import '@fontsource/jetbrains-mono/latin-400.css'
import './tokens.css'
import App from './App.tsx'
import { ChatDraftProvider } from './components/ChatDraftProvider'

import './appearance.css'

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <ChatDraftProvider>
      <App />
    </ChatDraftProvider>
  </StrictMode>,
)
