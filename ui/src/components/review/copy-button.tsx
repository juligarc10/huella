import { Check, Copy } from 'lucide-react'
import { useEffect, useState } from 'react'
import { toast } from 'sonner'

import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'

/**
 * Copia código al portapapeles. Recibe una función y no el texto, para que el
 * código (que puede ser largo) se arme solo al pulsar. Durante un momento
 * enseña que se copió, sin tapar nada con un aviso.
 */
export function CopyButton({ text, label = 'Copiar', className }: { text: () => string; label?: string; className?: string }) {
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    if (!copied) return
    const timer = window.setTimeout(() => setCopied(false), 1500)
    return () => window.clearTimeout(timer)
  }, [copied])
  const copy = () => {
    navigator.clipboard.writeText(text()).then(
      () => setCopied(true),
      () => toast.error('No se pudo copiar al portapapeles'),
    )
  }
  return (
    <Button
      type="button"
      size="sm"
      variant="outline"
      className={cn('h-7 gap-1 bg-card px-2 font-sans text-xs', className)}
      onClick={(event) => {
        // Dentro del diff, un clic en la fila marca la línea: el botón no debe hacerlo.
        event.stopPropagation()
        copy()
      }}
      aria-label={copied ? 'Copiado' : label}
    >
      {copied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />} {copied ? 'Copiado' : label}
    </Button>
  )
}
