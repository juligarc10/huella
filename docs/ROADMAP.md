# Hoja de ruta

Dónde está Huella y cómo seguir. Se actualiza al cerrar cada bloque de trabajo.

**Idea guía**: ningún código entra sin que alguien lo entienda. Huella ayuda a
revisar y comprender el código que escribe la IA, por tarea (lo que se va a
mergear), con lo que el agente declara mientras trabaja y una presentación
guiada del cambio.

## Dónde estamos (2026-12-03)

**Publicada**: v0.11.0 (sin migraciones nuevas; desde la 0.9.0, `huella setup` hace copia antes de migrar).

- **Revisión por tarea** (desde v0.4.0): una rama por micro contra la rama a la que se mergea, solo lo que está en commits.
- **El agente explica el cambio**, para alguien sin contexto del código ni del dominio:
  - mientras escribe, con `huella_record` (decisiones, explicaciones, conceptos…);
  - al terminar, con `huella_recorded` y `huella_storyline`: el problema, a quién afecta y la solución, escenarios antes y ahora, un caso de principio a fin, glosario y capítulos por ideas;
  - `huella_storyline` responde qué le falta, incluidos los ficheros que ningún capítulo menciona.
- **La presentación**:
  - una diapositiva por idea, o por fichero si no hay ideas, con los tests en su propia sección;
  - el rastro, veredictos siempre a mano y atajos (`r`, `u`);
  - preguntas al modelo desde cualquier diapositiva, también por qué se quitaron unas líneas, y «Pensar más» para una pregunta;
  - el código con colores, y cmd+clic para ver una definición;
  - columnas ajustables, a todo el ancho;
  - el mapa de la portada: cómo pasa la ejecución de un capítulo a otro;
  - ver solo lo nuevo desde una revisión anterior o un commit de la rama.
- **Tareas** filtradas por estado, con las que tienen cambios nuevos y un buscador; refrescar en cada vista.
- **Ajustes** en la aplicación: el modelo, la clave (en su fichero 600), probar la conexión y el idioma de las explicaciones.

**Desde v0.8.0**: entender el código a fondo, no solo el cambio.

- **Profundizar** en cualquier bloque o selección del diff: el *recorrido* (paso a paso con un ejemplo y sus valores) o las *reglas* (cada condición con sus líneas y los tests que la cubren). Se guardan por el hash del código (migración 25).
- **Entender este símbolo**, pestaña de la página del símbolo: la guía de una clase entera (para qué existe, glosario, casos de uso, dependencias, reglas por método con sus tests, recorridos, por qué es así según su historia, lo dudoso, orden de lectura y preguntas). Resume los métodos en tandas, cada uno guardado por su código, y luego la clase. Con el Qwen local, `RulesEngine` (25 métodos, 417 líneas) tarda unos 16 minutos la primera vez y unos 5 al rehacerla.
- **Contexto previo** de cada paso: lo que llaman sus líneas nuevas y no cambia en la revisión, con enlace a su guía.
- La skill pide registrar las reglas de negocio y la responsabilidad de cada clase.
- **Lectura guiada**, tercera vista de la revisión (también en sesiones): un caso con datos seguido por el código en orden de ejecución, parada a parada (llega, pasa, sale, por qué, transición desde la anterior) con los valores junto a las líneas, bifurcaciones y un apéndice con lo que no toca. Dos llamadas al modelo (elegir con un índice de pasos; contar con el código de las paradas); los valores tienen que citar líneas reales y los saltos sin llamada que los una se avisan. Migración 26.
- **Ajustes · Cómo leer una revisión**: la vista con la que se abre (por defecto, la última usada) y, opcional, pedir al agente código que se lea de arriba abajo (va en las instrucciones del MCP).
- La lectura guiada va en cinco momentos (vista general, recorrido, lo demás, comprobar y decidir), con un acompañante; cada parada dice cómo se llega a ella (la llamada, la vuelta a una parada anterior o el salto sin llamada), calculado del código. Si falta una parada, Huella la añade desde el código.
- **El agente cuenta** la lectura guiada (`huella_walkthrough`, con valores reales de los tests) y la guía de una clase (`huella_symbol_guide`); Huella lo comprueba contra el código y le devuelve lo que no cuadra (migración 27). Opcional en Ajustes.
- **Recordar lo comprobado**: respuestas de «Comprobar» y términos sabidos o por repasar (migración 28).
- Colores del código con tipos, métodos, campos y anotaciones distintos (paleta de GitHub).
- Las ediciones de ficheros grandes que Claude Code guarda sin el original se reconstruyen; la revisión de sesiones en worktrees compara con el worktree; tareas con «/» en la clave, borrar tareas.
- Sin probar con el modelo local: generar la lectura guiada con términos, preguntas y bloques.

**Desde v0.9.0**: que el agente registre lo que hace y leer más cómodo.

- **El fin de turno pide el registro** (migración 29): el código del turno sin nada registrado y las ramas con commits sin guion, una vez por cosa. La portada dice cuánto dejó explicado el agente.
- **Nivel de detalle** de las explicaciones (primera vez, conozco el dominio, conozco el código) para el agente y el modelo revisor: en Ajustes, en directo junto a cada pregunta y por repositorio (`[explain] detail`).
- **Leer más cómodo**: números de línea, enlaces de «línea 42» al código, Cmd+F (también en las diapositivas que no se ven) y la revisión de una tarea que se rehace tras un commit.
- **Impacto entre micros**: rutas de Spring y OpenAPI y temas de eventos de cada paso, y quién los usa en los otros repositorios de la tarea y en `[impact] repos`.
- En el editor, lo que declaró el agente sale en el hover; en una tarea, el código sin agente sale como «sin agente».
- Sin probar con una tarea real: si el agente responde bien a la petición de registro, y el impacto entre dos repositorios.

**Desde v0.10.0**: la revisión como sesión de comprensión.

- **«Comprender»**, la vista con que se abre una tarea: orientar, predecir, recorrer, investigar, comprobar y explicar y decidir.
- **Cada tipo de tarea se cuenta a su manera** (arreglo, funcionalidad, refactor, configuración, migración), con su plantilla en el guion.
- **Aprender al revisar**: objetivos al empezar, los tests como ejemplos, predecir antes de una parada, la traza del caso, «¿qué se rompería sin esto?», ordenar el flujo, «lo entiendo / tengo dudas» aparte del veredicto y explicarlo con tus palabras para aprobar (`[explain] teach_back`).
- **Lo acumulado**: «ya la conoces» en las clases revisadas antes, el repaso de los términos que costaron y «Lo que conoces», el mapa de lo entendido de cada sistema.
- **Leer mejor el código**: color y miga por clase, la pila de llamadas en la lectura guiada, los flujos independientes en carriles y `huella review workspace` para revisar en el IDE sin tocar la copia de trabajo.
- Migraciones 30 (lo entendido y la explicación) y 31 (el tiempo de cada momento, medido en local).
- Sin probar con una tarea real: que el agente escriba la plantilla, los ejemplos y las predicciones, y verlo todo en el navegador.

**Desde v0.11.0**: arreglos de «Comprender» tras usarla en RUMBO-1.

- **Sin repetir lo ya leído**: en «Investigar», la portada pliega lo que ya salió en «Orientar» y «Predecir».
- **Flujos que sirven**: la entrada es una función o una clase (no una constante), los flujos largos se parten
  en partes y se nombran con su capítulo; con un flujo elegido, el capítulo y el rastro solo enseñan lo suyo.
- **El mapa explica los vínculos**: cada flecha dice qué llamada la sostiene, al pulsarla se ve el camino paso a
  paso y se marca la que el agente no explica; `huella_storyline` pide flechas que digan qué se llama o se envía.
- **Seleccionar y copiar el código**, con un botón «Copiar» en cada paso y bloque.
- **Ningún botón de «Comprender» actúa en otro sitio sin decirlo**: los enlaces a un paso lo abren en
  «Investigar», el que sale a «Pasos» lo dice y al volver se sigue donde se estaba; la respuesta del modelo a tu
  explicación sale en su panel.
- **Tests de interfaz** (Vitest y Testing Library), también en la CI.
- Sin probar con una tarea real: «Revisar este paso» de una parada de «Recorrer» y el contraste del modelo en
  el panel (cubiertos por tests).

La primera prueba con un agente real fue DUNGEON-1: de 113 a 21 diapositivas y sin errores de fondo, pero las explicaciones aún describen más que explican, y calla cosas que solo se ven contrastando con el código.

## Cómo retomarlo

1. Instalar `main` y migrar con copia:
   ```sh
   cargo build --release -p huella-cli
   rm -f ~/.local/bin/huella   # en macOS, copiar encima invalida la firma y el sistema lo mata
   cp target/release/huella ~/.local/bin/huella
   huella setup        # copia de la base de datos, migración y skill actualizada
   ```
2. En **Ajustes** de `huella ui`, poner el modelo local, su contexto real (65536, o
   131072 si se sube el de llama.cpp), la clave y el idioma, y «Probar conexión».
3. Abrir una sesión **nueva** de Claude Code, para que cargue las herramientas de
   Huella (`huella_record`, `huella_storyline`) y la skill. Trabajar con ellas es
   también la prueba real de todo lo anterior: la tarea siguiente debería verse
   en la presentación «Contada por el agente».

## Siguientes pasos, por orden

### 0. Para la v0.11 (pedidos tras usar v0.10.0, 2026-12-02)

Lo que se notó al revisar RUMBO-1 en «Comprender». Va antes que lo nuevo: son fallos de lo que ya está.

**Hecho** (#70): «Revisar este flujo» lleva a «Investigar» con el flujo aplicado, y la presentación tiene un
selector de flujo sincronizado con «Comprender».

**Publicado en la v0.11.0**: los puntos 1, 2, 3, 4, 5, 7 y 8. **Pendiente**: el 6, a falta de un caso que lo
reproduzca.

1. **Que «Comprender» no repita lo ya leído.** La portada de la presentación (`Cover` en
   `ui/src/components/review/presentation.tsx`) se escribió para usarse sola. Dentro de «Investigar» vuelve a
   enseñar lo que ya salió en «Orientar» y «Predecir» (`comprehend.tsx`): el resumen y el tipo de tarea, la
   plantilla, los tests como ejemplos, los objetivos, el repaso de términos, los flujos independientes, el
   problema, a quién afecta y la solución, y lo que registró el agente. Son ocho bloques repetidos.
   - `Presentation` recibe que va dentro de «Comprender» y, en ese caso, la portada deja solo lo que no se ha
     visto: el mapa, el recorrido, los escenarios, «De un vistazo», la auditoría y el contexto.
   - Lo ya leído se resume en una línea plegada («Ya lo viste en Orientar»), por si se quiere volver a ver.
   - Los carriles de flujos salen de esa portada: en «Investigar» ya está el selector.
2. **Filtrar por flujo también el capítulo y el rastro.** Con un flujo elegido, la diapositiva de capítulo
   sigue listando todos sus símbolos (65 en el capítulo 4 de RUMBO-1, con WheelEncoders de 5 pasos), y el
   rastro de puntos enseña todas las diapositivas. Deben quedarse con lo del flujo.
3. **Mejores flujos.** En RUMBO-1, `scanFromFunction` se lleva 199 de 326 pasos y «Cambios sueltos», otros 71:
   dos tercios de la tarea en dos listas inmanejables. Además, salen como entradas constantes
   (`FRONT_HALF_WIDTH`, `NOISE_SLIDERS`), porque la entrada es «lo que nadie del cambio llama».
   - Que la entrada sea una función o una clase; las constantes y la configuración van con quien las usa.
   - Partir un flujo grande (más de unos 40 pasos) por el siguiente nivel de llamadas.
   - Nombrar el flujo con el capítulo del guion que más pasos suyos tenga, si lo hay.
4. **Un mapa que explique los vínculos.** `FlowMap` (`flow-map.tsx`) dibuja los capítulos como cajas y
   las flechas de `story.flow` con su etiqueta. Si el guion no da la etiqueta, o da una vaga, la flecha no
   explica nada, y no se ve qué hay entre una caja y otra. Propuesta:
   - En cada flecha, las llamadas reales que la sostienen («`TeleopBrain.tick` → `DeadReckoning.update`»):
     salen de las llamadas entre pasos, que ya se calculan para los flujos y la pila de la lectura guiada.
   - Al pulsar una flecha, el camino paso a paso entre los dos capítulos, con un enlace a cada paso.
   - Una flecha sin etiqueta ni llamadas que la sostengan, marcada como «el agente no dice cómo se pasa».
   - En `huella_storyline`, pedir que cada `flow` diga qué se llama o qué se envía, y avisar si falta.
5. **Seleccionar y copiar código.** Cada línea del diff tiene `select-none` y un `onClick` que la marca para
   comentar (`diff.tsx`, en la fila de cada línea), así que no se puede seleccionar el código.
   - Quitar `select-none` de la fila y dejarlo solo en los márgenes (número de línea y `+`/`−`).
   - Al hacer clic, no marcar la línea si hay texto seleccionado (`window.getSelection()`).
   - Botón «Copiar» en cada paso, en los bloques `code` y en la vista del fichero. Copia el código
     nuevo, sin `+` ni `−`.
6. **Bloques de código vacíos.** El servidor ya descarta un bloque `code` sin texto (`blocks::sanitize`),
   así que el bloque vacío viene de otro sitio. Hace falta un caso para reproducirlo (en qué tarea y en qué
   diapositiva). Hay tres sospechosos:
   - un diff de idea cuyas líneas quedan todas plegadas o escondidas;
   - «Ver la llamada en su código» en la lectura guiada con un fragmento vacío;
   - un bloque cuyo contenido el agente puso en `items` y no en `text`.
   Sea cual sea, que la UI no pinte un recuadro sin contenido.
7. **Tests de interfaz mínimos.** No hay ninguno, y el fallo de #70 lo habría cazado uno. Vitest y Testing
   Library para los caminos de «Comprender», el filtro por flujo y el selector.
   **Hecho** (`feature/tests-interfaz`): `pnpm --dir ui test`, también en la CI. Cubre «Revisar este flujo»
   (el fallo de #70), las tarjetas y el selector de flujos, el rastro limitado al flujo, la detección de flujos y
   lo que une dos capítulos del mapa. Los datos de prueba salen de `ui/src/test/fixtures.ts`.
8. **Que ningún otro botón de «Comprender» actúe en otro momento sin decirlo**, como pasaba en #70: cada
   botón hace algo visible donde se está o lleva a donde tiene efecto.
   **Hecho** (`feature/botones-comprender`). Se repasaron todos; tres sacaban de «Comprender» a «Pasos» sin
   decirlo y uno respondía en otra vista:
   - Los enlaces a un paso (en «Orientar», «Predecir», «Explicar y decidir» y en las paradas de «Recorrer»)
     abren ese paso en «Investigar»; si el flujo elegido no lo incluye, se quita.
   - «En detalle», dentro de «Comprender», se llama «Abrir en «Pasos»» y dice que sale; al volver se sigue en
     el mismo momento y flujo (se recuerda en la pestaña).
   - «Que la contraste el modelo» enseña la respuesta en el propio panel, no solo en «Preguntar».

Antes de construir más, una revisión real entera con la v0.11 (el punto 3 y el 4 de abajo).

### 1. Arreglos y lectura cómoda (pedidos tras usar v0.8.0)

Lo que se nota en cada revisión. Es poco trabajo y va antes que lo nuevo.

**Hecho en `feature/registro-obligatorio`** (2026-11-18): los cinco puntos, con lo que se describe abajo. El
nivel de detalle tiene tres niveles (*primera vez*, *conozco el dominio*, *conozco el código*); se elige en
Ajustes y, para el modelo revisor, en directo junto a cada «Pensar más». Pendiente:

- Que Cmd+F busque también en las diapositivas de la presentación que no se ven y salte a ellas: hoy solo
  busca en lo que hay en pantalla.
- El nivel de detalle por repositorio en `.huella.toml`.
- Probar los niveles con el Qwen local.

- **Tras un commit, la tarea dice que no hay nada que revisar hasta reiniciar.** Causa: `load_review`
  (`crates/huella-cli/src/ui.rs`) deja en memoria la última revisión cargada y no mira si la rama ha
  avanzado. Como una tarea solo revisa lo que está en commits, la revisión vacía de antes del commit se
  queda ahí. «Refrescar» la vacía (`POST review/<id>/refresh`), pero nada lo hace solo. Arreglo:
  - guardar junto a la revisión en memoria el commit de cada rama (`git rev-parse`, barato) y volver a
    cargarla si alguno cambió;
  - en la UI, volver a pedir la revisión y la lista de tareas al volver a la ventana (hoy
    `refetchOnWindowFocus` está apagado y la revisión vale 60 s).
  - Lo mismo vale para «cambios nuevos» en la lista de tareas.
- **Nivel de detalle de las explicaciones.** Hoy todos los prompts van dirigidos a alguien sin contexto,
  pero sin poder ajustarlo, y lo que mejor funciona es pedirlo de forma explícita: «explícalo como para
  alguien sin contexto, como si fuese la primera vez». Propuesta:
  - Ajuste global en «Cómo leer una revisión» con tres niveles: *primera vez* (sin contexto del código ni
    del dominio, cada término definido, un ejemplo con datos), *conozco el dominio* (sin glosario de
    negocio) y *conozco el código* (solo lo nuevo y el porqué).
  - Se añade en un solo sitio, igual que el idioma (`crates/huella-cli/src/language.rs` envuelve el
    modelo y añade la regla al final de cada instrucción), así que no hay que tocar cada prompt.
  - Para el agente, va en las instrucciones del MCP, como `narrative_code`.
  - En cualquier explicación o respuesta, un botón «Explícamelo como si fuera la primera vez» que la
    rehace con ese nivel solo para ese bloque (sirve para profundizar, preguntas, guía de símbolo y
    lectura guiada).
- **Números de línea junto al código.** El agente y el modelo hablan de líneas, pero el diff no las
  enseña. `DiffLine` (`crates/huella-review`) no lleva número, y calcularlo en la UI desde `step.line`
  falla cuando un paso tiene varios trozos o hay líneas plegadas. Por eso:
  - el servidor manda con cada línea su número nuevo y, en las quitadas, el viejo;
  - la UI los pinta en un margen, también en la lectura guiada, la guía de símbolo y los bloques `code`;
  - las líneas plegadas dicen qué rango esconden («líneas 120–148»).
- **Enlazar las referencias a líneas.** Detectar en el texto del agente y del modelo «línea 42»,
  «líneas 40–45», «L42» y `Fichero.java:42`, y convertirlas en enlaces que saltan a la línea, la
  despliegan si está plegada y la hacen parpadear (se reutiliza lo de `idea-parts.tsx`, que ya lo hace
  con los puntos).
  - Sin fichero, se refiere al del paso o idea en que aparece; si la línea no está en lo que se ve, se
    abre el paso que la contiene o la vista del fichero.
  - Pedir en los prompts y en la skill que las referencias vayan como `fichero:línea` para que no haya
    ambigüedad.
- **Cmd+F para buscar en la página.** El navegador no basta: la app de escritorio (Tauri, WKWebView) no
  trae buscador y el código plegado no lo encuentra nadie. Buscador propio con Cmd+F:
  - resalta con la CSS Custom Highlight API sin tocar el DOM;
  - siguiente y anterior con Enter y Mayús+Enter, y despliega lo plegado que coincida;
  - el contador «3 de 12»;
  - en la presentación, busca también en las diapositivas que no se ven y salta a ellas.

### 2. Que el agente registre lo que hace (hecho en la rama `feature/hook-registro`)

**Hecho** (2026-11-18), con un ajuste tras probarlo sobre una sesión real: solo se pide lo del **último
turno con código**, porque pedirlo todo daba 175 pasos de golpe en una sesión larga. La portada de
DUNGEON-1 dice ahora «7 de 168 pasos con algo registrado». Queda ver con una tarea nueva si el agente
responde bien a la petición y si sube esa proporción.

El uso real (36 registros en 11 días, 27 de tipo `decision`; DUNGEON-1 con 155 ediciones y 12 registros)
dice que el registro depende demasiado de la buena voluntad del agente, y todo lo demás sale de él.

- El hook `Stop` pide `huella_record` para los pasos sin registro que no se saltan (no solo los
  obligatorios) y `huella_storyline` cuando la rama tiene commits más nuevos que el último guion. Cada
  cosa se pide una sola vez por su contenido (migración 29, `record_request`, ya hecha). Activado por
  defecto y desactivable en `.huella.toml`.
- En la portada, cuánto de la tarea está registrado y qué no.

### 2a. La sesión de comprensión (decidido, 2026-11-28)

El concepto cambia: la unidad deja de ser una presentación de diapositivas y pasa a ser una **sesión de
comprensión por flujo**, en seis momentos que siguen PRIMM:
1. **Orientar:** problema, objetivos, mapa de flujos y la plantilla de su tipo de tarea.
2. **Predecir:** los tests del flujo como ejemplos Given/When/Then, antes de la implementación.
3. **Recorrer:** la lectura guiada con la pila de llamadas, la tabla de traza y las líneas clave.
4. **Investigar:** profundizar, preguntar y el resto de pasos del flujo.
5. **Comprobar:** «¿qué se rompe si…?» y ordenar las llamadas del flujo.
6. **Explicar y decidir.**

El segundo pilar es el **conocimiento acumulado por repositorio**: lo que has entendido de ese sistema
(términos, clases y reglas) retira las ayudas y vuelve cuando conviene repasarlo.

- **El agente escribe el material de aprendizaje** en el guion: el tipo, su plantilla, los ejemplos, las
  predicciones con su respuesta, los valores de la traza y lo que se rompe. Huella lo comprueba contra el
  código. El modelo revisor queda para lo que surge al revisar.
- **Vistas:** una sección nueva, «Comprender», compuesta con las piezas actuales, como vista por defecto.
  Presentación y Lectura guiada siguen un par de versiones sin mejoras nuevas y luego se quitan.
- **Explicarlo con tus palabras:** `[explain] teach_back`, por defecto obligatorio si hay pasos obligatorios.
- **Tests como ejemplos:** van antes de la implementación, en «Predecir».

**Fase A, hecha** (rama `feature/aprendizaje-fase-a`): el tipo de tarea y su plantilla, «Al terminar sabrás
responder», «Lo entiendo / Tengo dudas» aparte del veredicto y la explicación con tus palabras al cerrar
(migración 30).

**Fases B, C y D, hechas** (rama `feature/aprendizaje-fases-bcd`):
- **B:** los tests como ejemplos (`examples` en el guion), predecir antes de una parada (`predict` en
  `huella_walkthrough`), la traza del caso, «¿qué se rompería sin esto?» antes de leerlo y ordenar el flujo.
- **C:** «ya la conoces» en las clases revisadas en otras tareas, y el repaso de los términos que costaron.
- **D:** «Comprender», la vista por defecto de una tarea, y el tiempo de cada momento medido en local
  (migración 31).

**También hecho** (rama `feature/mapa-conocimiento`): «Lo que conoces», el mapa de lo entendido de cada
sistema (lo revisado por repositorio y fichero, las dudas, los términos y el tiempo medio por momento), y que
el modelo revisor contraste tu explicación si lo pides.

**Siguiente:** probarlo con una tarea real (que el agente escriba ejemplos, predicciones y plantilla) y, con el
tiempo medido, decidir cuándo quitar Presentación y Recorrido. Más adelante, añadir al mapa las reglas de
negocio que se explicaron (de lo registrado y de las guías de símbolo).

### 2b. La revisión como aprendizaje (propuesta, 2026-11-28)

Revisar bien es construir el modelo mental del cambio. Se aplican métodos de enseñanza con evidencia,
adaptados a lo que ya hay. Por orden de impacto y coste:

1. **Plantillas por tipo de tarea.** Un arreglo, una funcionalidad y un refactor no se entienden igual:
   - *arreglo*: síntoma → causa raíz → arreglo → el test que lo reproduce → dónde más podría pasar;
   - *funcionalidad*: caso de uso → flujos → datos → efectos;
   - *refactor*: qué no cambia (el invariante) → tabla de antes y después de lo movido o renombrado → los
     tests que lo garantizan;
   - *configuración, dependencias o infraestructura*: qué cambia al ejecutar, riesgos y cómo deshacerlo;
   - *migración*: qué datos toca, cuántos y si se puede deshacer.

   El tipo sale del prefijo de la rama (`bugfix/`, `feature/`), de la forma del diff (muchos renombrados
   apuntan a refactor) y de lo que declare el agente. Lo que le falta al guion depende del tipo, como ya
   depende del nivel de detalle.
2. **Explicarlo con tus palabras** (técnica de Feynman o *teach-back*) y separar «lo entiendo / tengo dudas»
   del veredicto. Al cerrar, escribes en dos frases qué hace el cambio y el modelo lo contrasta con el
   guion. Una duda abre la pregunta, ya escrita y con el nivel «primera vez». Es la forma de cumplir «ningún
   código entra sin que alguien lo entienda».
3. **Objetivos al empezar y predicción durante el recorrido** (práctica de recuperación). La portada dice
   «al terminar sabrás responder…», con las preguntas del guion. En la lectura guiada, antes de entrar en una
   llamada: «¿qué crees que devuelve con estos datos?». Primero se responde y luego se ve. «Comprobar» se
   reparte por el recorrido en vez de quedarse al final.
4. **Un andamiaje que se retira con lo aprendido.** Los términos ya sabidos no se vuelven a explicar, y una
   clase revisada en tareas anteriores dice «ya conoces X: aquí solo lo nuevo». Un término por repasar
   vuelve en la portada de la siguiente tarea (repetición espaciada).
5. **Doble codificación sin depender del agente.** Diagramas de secuencia del caso, sacados de la pila de
   llamadas, y el mapa de flujos junto al código.
6. **El caso con datos como hilo de todas las vistas** (ejemplo resuelto). Los valores del caso junto a sus
   líneas también en la presentación, no solo en la lectura guiada.
7. **Un solo camino recomendado.** Orientarse (portada y flujos) → recorrer (lectura guiada por flujo) →
   lo que queda, por pasos → explicarlo y decidir. Las demás vistas quedan como salidas. Tres vistas
   paralelas reparten la atención.

**Medir** si sirve, en local: tiempo por diapositiva, dudas abiertas y preguntas hechas. Junto con el banco
de calidad de DUNGEON-1, dice qué cambio ayuda de verdad.

**Hecho de los pedidos de esta tanda** (rama `feature/revision-guiada`): `huella review workspace` para el
IDE, el color y la miga por clase, la pila de llamadas en la lectura guiada y los flujos independientes en
carriles.

### 3. Comprobar la calidad con tareas reales

- Volver a contar DUNGEON-1 con la skill de v0.8.0 y ver si las ideas pasan de catálogo a explicación, y si el problema y los escenarios se entienden sin leer el código.
- Probar una tarea real de trabajo (varios micros, rama de sprint) y las guías del modelo local, que aún no se han visto con el contexto nuevo.
- Ajustar la skill (`crates/huella-cli/src/setup/huella-registro.md`) según lo que salga.

### 4. Lo construido que aún no se ha usado

Ya existen, pero el uso real (base de datos, 2026-11-16) es cero: antes de construir más, usarlos y ver
si sirven.

- **Auditar el guion del agente**: «Contrastar con el diff» en la portada (v0.7.0, `review_audit`).
- **Preguntas activas y aprendizaje**: «Comprobar» y los términos sabidos o por repasar (v0.8.0,
  `learning_check` y `learning_term`, con su interruptor en Ajustes).
- **Devolver al agente lo que pide la revisión**: `huella_review_feedback` y «Pedir cambios».
- **Profundizar**, **lectura guiada** y **guía de símbolo** (v0.8.0).

Si alguno no se usa porque está escondido (la auditoría depende de un botón), valorar lanzarlo solo al
abrir la tarea.

### 5. Pendientes

- **Impacto entre micros, hecho** (rama `feature/impacto-entre-micros`): rutas de Spring y operaciones
  OpenAPI, temas de Kafka/Rabbit/JMS, y sus usos en los otros repositorios de la tarea y los de
  `[impact] repos`. Probado contra un repositorio Spring real (contract-first); falta un caso real entre
  dos repositorios. Sin cubrir: especificaciones en JSON o con `$ref` a otros ficheros, anotaciones en
  varias líneas y URLs que se arman por trozos.

**Hecho** (2026-11-18): en una tarea, el código que no escribió un agente sale como «sin agente» y no
como «sin explicación»; y el hover del editor enseña lo que declaró el agente, recolocado por su símbolo,
antes que la historia de ediciones. También: Cmd+F dice en qué otras diapositivas aparece lo que se
busca y salta a ellas, y un repositorio puede fijar el nivel de detalle para todo el equipo
(`[explain] detail` en `.huella.toml`).

## Más adelante

- **F8**: procedencia en git notes, `huella check` y un check en GitHub para que el CI exija la revisión de lo obligatorio.
- **F9**: formato abierto, que es en parte `huella.storyline/v1`. Antes de fijarlo, mirar iniciativas existentes de atribución de código de IA.
- **Aplicación de escritorio**: notificaciones (puntos de control), enlaces `huella://` y onboarding en lugar de `huella setup`.
- Registro de la extensión de Zed y binario para Linux ARM.
- Mantenimiento: las acciones de GitHub que aún usan Node 20 y el cambio de `ubuntu-latest` a Ubuntu 26.
