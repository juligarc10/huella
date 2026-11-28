//! Memoria persistente de Huella en SQLite.
//!
//! Un único fichero guarda, por transcripción, hasta dónde se ha leído; por
//! edición, su contexto y los símbolos que tocó o borró. Las ediciones se
//! identifican por el id del evento del agente, así que volver a indexar la
//! misma transcripción no duplica nada.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use huella_core::redact::{REDACTION_VERSION, redact};
use huella_core::{
    AnchorOutcome, Confidence, EditContext, EditKind, FileEdit, Fingerprint, SymbolKind, TranscriptCursor,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("error de SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("no se pudo crear el directorio de la base de datos {path}: {source}")]
    CreateDir { path: String, source: std::io::Error },
    #[error(
        "la base de datos tiene la versión de esquema {found}, más nueva que la que entiende este binario ({supported})"
    )]
    NewerSchema { found: i64, supported: i64 },
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Versión de esquema que entiende este binario.
fn supported_schema() -> i64 {
    i64::try_from(MIGRATIONS.len()).expect("pocas migraciones")
}

/// Migraciones en orden; la posición + 1 es la versión de esquema.
const MIGRATIONS: &[&str] = &[
    r"
    CREATE TABLE transcript (
        path        TEXT PRIMARY KEY,
        offset      INTEGER NOT NULL,
        prompt      TEXT,
        rationale   TEXT
    );
    CREATE TABLE session (
        id          TEXT PRIMARY KEY,
        agent       TEXT NOT NULL,
        cwd         TEXT,
        first_at    TEXT,
        last_at     TEXT
    );
    CREATE TABLE edit (
        id                TEXT PRIMARY KEY,
        session_id        TEXT NOT NULL REFERENCES session(id),
        at                TEXT,
        path              TEXT NOT NULL,
        kind              TEXT NOT NULL,
        status            TEXT NOT NULL,
        confidence        TEXT,
        module_level      INTEGER NOT NULL DEFAULT 0,
        unresolved_reason TEXT,
        prompt            TEXT,
        rationale         TEXT,
        changed_lines     TEXT NOT NULL
    );
    CREATE INDEX edit_by_path ON edit(path, at);
    CREATE TABLE edit_symbol (
        edit_id         TEXT NOT NULL REFERENCES edit(id) ON DELETE CASCADE,
        role            TEXT NOT NULL CHECK (role IN ('touched', 'removed')),
        qualified_name  TEXT NOT NULL,
        kind            TEXT NOT NULL,
        start_line      INTEGER NOT NULL,
        end_line        INTEGER NOT NULL,
        body_hash       TEXT NOT NULL,
        PRIMARY KEY (edit_id, role, qualified_name)
    );
    CREATE INDEX edit_symbol_by_name ON edit_symbol(qualified_name);
",
    r"
    CREATE TABLE decision (
        id              INTEGER PRIMARY KEY,
        session_id      TEXT NOT NULL,
        project         TEXT,
        title           TEXT NOT NULL,
        decision        TEXT NOT NULL,
        rationale       TEXT NOT NULL,
        alternatives    TEXT NOT NULL,
        status          TEXT NOT NULL,
        superseded_by   TEXT,
        decided_at      TEXT,
        extractor       TEXT NOT NULL
    );
    CREATE INDEX decision_by_session ON decision(session_id);
    CREATE TABLE decision_entity (
        decision_id     INTEGER NOT NULL REFERENCES decision(id) ON DELETE CASCADE,
        entity          TEXT NOT NULL,
        PRIMARY KEY (decision_id, entity)
    );
    CREATE INDEX decision_entity_by_entity ON decision_entity(entity);
    CREATE TABLE decision_extraction (
        session_id      TEXT PRIMARY KEY,
        turns           INTEGER NOT NULL,
        extractor       TEXT NOT NULL
    );
",
    r"
    CREATE TABLE review_mark (
        session_id      TEXT NOT NULL,
        step_key        TEXT NOT NULL,
        content_hash    TEXT NOT NULL,
        reviewed_at     TEXT NOT NULL,
        PRIMARY KEY (session_id, step_key)
    );
",
    r"
    CREATE TABLE review_narration (
        session_id      TEXT NOT NULL,
        turn            INTEGER NOT NULL,
        input_hash      TEXT NOT NULL,
        model           TEXT NOT NULL,
        narration       TEXT NOT NULL,
        created_at      TEXT NOT NULL,
        PRIMARY KEY (session_id, turn)
    );
",
    r"
    CREATE TABLE review_active (
        id              INTEGER PRIMARY KEY CHECK (id = 1),
        session_id      TEXT NOT NULL,
        started_at      TEXT NOT NULL
    );
",
    r"
    CREATE TABLE review_workspace (
        session_id      TEXT PRIMARY KEY,
        repo            TEXT NOT NULL,
        path            TEXT NOT NULL,
        branch          TEXT NOT NULL,
        created_at      TEXT NOT NULL
    );
",
    // Huella del cuerpo independiente del nombre (renombrados y movimientos).
    // Se vuelven a leer las transcripciones desde el principio para rellenarla
    // en las ediciones ya indexadas que aún tienen transcripción.
    r"
    ALTER TABLE edit_symbol ADD COLUMN shape_hash TEXT;
    ALTER TABLE edit_symbol ADD COLUMN sketch BLOB;
    ALTER TABLE edit_symbol ADD COLUMN tokens INTEGER;
    ALTER TABLE edit_symbol ADD COLUMN own_name TEXT;
    CREATE INDEX edit_symbol_by_shape ON edit_symbol(shape_hash);
    CREATE INDEX edit_symbol_by_own_name ON edit_symbol(own_name);
    UPDATE transcript SET offset = 0, prompt = NULL, rationale = NULL;
",
    // Búsqueda de texto. Las decisiones se indexan con disparadores sobre su
    // tabla; las ediciones, desde Rust al guardarlas (su texto junta varias
    // tablas y parte los identificadores), y las ya guardadas al abrir.
    r"
    CREATE VIRTUAL TABLE edit_fts USING fts5(body, symbols, tokenize = 'unicode61 remove_diacritics 2');
    CREATE VIRTUAL TABLE decision_fts USING fts5(
        title, decision, rationale, alternatives,
        content = 'decision', content_rowid = 'id', tokenize = 'unicode61 remove_diacritics 2'
    );
    INSERT INTO decision_fts(decision_fts) VALUES ('rebuild');
    CREATE TRIGGER decision_fts_insert AFTER INSERT ON decision BEGIN
        INSERT INTO decision_fts(rowid, title, decision, rationale, alternatives)
        VALUES (new.id, new.title, new.decision, new.rationale, new.alternatives);
    END;
    CREATE TRIGGER decision_fts_delete AFTER DELETE ON decision BEGIN
        INSERT INTO decision_fts(decision_fts, rowid, title, decision, rationale, alternatives)
        VALUES ('delete', old.id, old.title, old.decision, old.rationale, old.alternatives);
    END;
    CREATE TRIGGER decision_fts_update AFTER UPDATE ON decision BEGIN
        INSERT INTO decision_fts(decision_fts, rowid, title, decision, rationale, alternatives)
        VALUES ('delete', old.id, old.title, old.decision, old.rationale, old.alternatives);
        INSERT INTO decision_fts(rowid, title, decision, rationale, alternatives)
        VALUES (new.id, new.title, new.decision, new.rationale, new.alternatives);
    END;
",
    // Ciclo de vida entre sesiones. Cada decisión tiene un id estable (sesión
    // y título) que sobrevive a volver a extraer; los reemplazos entre
    // sesiones pertenecen a la sesión nueva y las correcciones a mano se
    // guardan aparte, así que volver a extraer una sesión no pisa ninguno.
    r"
    ALTER TABLE decision ADD COLUMN uid TEXT;
    ALTER TABLE decision ADD COLUMN scope TEXT NOT NULL DEFAULT 'project';
    ALTER TABLE decision ADD COLUMN scope_path TEXT;
    CREATE INDEX decision_by_uid ON decision(uid);
    CREATE TABLE decision_supersession (
        old_uid         TEXT NOT NULL,
        new_session_id  TEXT NOT NULL,
        new_title       TEXT NOT NULL,
        PRIMARY KEY (old_uid, new_session_id)
    );
    CREATE TABLE decision_override (
        uid             TEXT PRIMARY KEY,
        status          TEXT NOT NULL,
        at              TEXT NOT NULL
    );
    CREATE VIEW decision_view AS
    SELECT d.*,
           COALESCE(o.status, CASE WHEN x.new_title IS NOT NULL THEN 'superseded' ELSE d.status END)
               AS effective_status,
           CASE WHEN COALESCE(o.status, 'superseded') = 'superseded'
                THEN COALESCE(d.superseded_by, x.new_title) END AS effective_superseded_by,
           o.status IS NOT NULL AS overridden
    FROM decision d
    LEFT JOIN decision_override o ON o.uid = d.uid
    LEFT JOIN (SELECT old_uid, MIN(new_title) AS new_title FROM decision_supersession GROUP BY old_uid) x
           ON x.old_uid = d.uid;
",
    // Vectores para la búsqueda por significado, por modelo: cambiar de
    // modelo no mezcla espacios. El hash del texto dice si hay que recalcular.
    r"
    CREATE TABLE embedding (
        key             TEXT NOT NULL,
        model           TEXT NOT NULL,
        text_hash       TEXT NOT NULL,
        vector          BLOB NOT NULL,
        PRIMARY KEY (key, model)
    );
",
    // Versión de las reglas de redacción con la que se limpió lo guardado.
    r"
    CREATE TABLE redaction_state (
        id              INTEGER PRIMARY KEY CHECK (id = 1),
        version         INTEGER NOT NULL
    );
",
    // Revisión completa: veredicto por paso, estado de cada sesión en la
    // bandeja, comentarios para el agente y preguntas a la sesión.
    r"
    ALTER TABLE review_mark ADD COLUMN verdict TEXT NOT NULL DEFAULT 'ok';
    CREATE TABLE review_state (
        session_id      TEXT PRIMARY KEY,
        status          TEXT NOT NULL,
        steps           INTEGER,
        updated_at      TEXT NOT NULL
    );
    CREATE TABLE review_comment (
        id              INTEGER PRIMARY KEY,
        session_id      TEXT NOT NULL,
        step_key        TEXT NOT NULL,
        path            TEXT NOT NULL,
        symbol          TEXT,
        quote           TEXT,
        body            TEXT NOT NULL,
        status          TEXT NOT NULL DEFAULT 'open',
        created_at      TEXT NOT NULL,
        resolved_at     TEXT,
        resolution      TEXT
    );
    CREATE INDEX review_comment_by_session ON review_comment(session_id);
    CREATE TABLE review_question (
        id              INTEGER PRIMARY KEY,
        session_id      TEXT NOT NULL,
        step_key        TEXT,
        question        TEXT NOT NULL,
        answer          TEXT NOT NULL,
        model           TEXT NOT NULL,
        created_at      TEXT NOT NULL
    );
    CREATE INDEX review_question_by_session ON review_question(session_id);
",
    // 13: cobertura de la petición de cada turno, generada con un modelo.
    r"
    CREATE TABLE review_coverage (
        session_id      TEXT NOT NULL,
        turn            INTEGER NOT NULL,
        input_hash      TEXT NOT NULL,
        model           TEXT NOT NULL,
        coverage        TEXT NOT NULL,
        created_at      TEXT NOT NULL,
        PRIMARY KEY (session_id, turn)
    );
",
    // 14: preguntas sobre un trozo de código, ancladas al fichero y al texto
    // seleccionado (no a números de línea, que cambian).
    r"
    CREATE TABLE code_question (
        id              INTEGER PRIMARY KEY,
        path            TEXT NOT NULL,
        start_line      INTEGER NOT NULL,
        end_line        INTEGER NOT NULL,
        quote           TEXT NOT NULL,
        question        TEXT NOT NULL,
        answer          TEXT NOT NULL,
        model           TEXT NOT NULL,
        created_at      TEXT NOT NULL
    );
    CREATE INDEX code_question_by_path ON code_question(path);
",
    // 15: guía de cada paso (explicación, recorrido y comprobaciones) y qué
    // comprobaciones marcó la persona.
    r"
    CREATE TABLE review_guide (
        session_id      TEXT NOT NULL,
        step_key        TEXT NOT NULL,
        input_hash      TEXT NOT NULL,
        model           TEXT NOT NULL,
        guide           TEXT NOT NULL,
        checked         TEXT NOT NULL DEFAULT '[]',
        created_at      TEXT NOT NULL,
        PRIMARY KEY (session_id, step_key)
    );
",
    // 16: lo último que se contó de una sesión al acabar un turno, para que el
    // agente no tenga que esperar a recalcular la revisión en cada edición.
    r"
    CREATE TABLE session_checkpoint (
        session_id      TEXT PRIMARY KEY,
        must_total      INTEGER NOT NULL,
        must_pending    INTEGER NOT NULL,
        checked_at      TEXT NOT NULL
    );
",
    // 17: tareas (una petición de JIRA u otra) y la rama de cada repositorio
    // que la implementa, con la rama a la que se va a mergear.
    r"
    CREATE TABLE task (
        key             TEXT PRIMARY KEY,
        title           TEXT,
        description     TEXT NOT NULL DEFAULT '',
        created_at      TEXT NOT NULL,
        updated_at      TEXT NOT NULL
    );
    CREATE TABLE task_repo (
        task_key        TEXT NOT NULL REFERENCES task(key) ON DELETE CASCADE,
        repo            TEXT NOT NULL,
        branch          TEXT NOT NULL,
        target          TEXT,
        PRIMARY KEY (task_key, repo)
    );
",
    // 18: lo que el agente declara mientras escribe (decisiones, suposiciones,
    // lo que no comprobó, cómo funciona), anclado al símbolo con su texto de
    // entonces para saber si sigue vigente.
    r"
    CREATE TABLE declaration (
        id              INTEGER PRIMARY KEY,
        recorded_at     TEXT NOT NULL,
        path            TEXT NOT NULL,
        symbol          TEXT,
        start_line      INTEGER NOT NULL,
        end_line        INTEGER NOT NULL,
        snapshot        TEXT NOT NULL,
        repo            TEXT,
        branch          TEXT,
        kind            TEXT NOT NULL,
        summary         TEXT NOT NULL,
        how             TEXT,
        alternatives    TEXT NOT NULL DEFAULT '[]',
        assumptions     TEXT NOT NULL DEFAULT '[]',
        unverified      TEXT NOT NULL DEFAULT '[]',
        confidence      TEXT,
        review_hint     TEXT
    );
    CREATE INDEX declaration_by_path ON declaration(path);
",
    // 19: la rama de una tarea, para encontrarla en cada repositorio cuando su
    // nombre no lleva la clave.
    r"
    ALTER TABLE task ADD COLUMN branch TEXT;
",
    // 20: el guion de una revisión: requisitos, capítulos en el orden en que
    // funciona lo añadido y lo que queda fuera, generado por un modelo.
    r"
    CREATE TABLE review_storyline (
        review_id       TEXT PRIMARY KEY,
        input_hash      TEXT NOT NULL,
        model           TEXT NOT NULL,
        storyline       TEXT NOT NULL,
        created_at      TEXT NOT NULL
    );
",
    // 21: el guion que declara el agente que hizo el cambio
    // (huella.storyline/v1), con cada repositorio y rama que toca: una tarea lo
    // encuentra desde cualquiera de ellos.
    r"
    CREATE TABLE declared_storyline (
        id              INTEGER PRIMARY KEY,
        recorded_at     TEXT NOT NULL,
        storyline       TEXT NOT NULL
    );
    CREATE TABLE declared_storyline_repo (
        storyline_id    INTEGER NOT NULL REFERENCES declared_storyline(id) ON DELETE CASCADE,
        repo            TEXT NOT NULL,
        branch          TEXT NOT NULL,
        PRIMARY KEY (storyline_id, repo, branch)
    );
    CREATE INDEX declared_storyline_by_repo ON declared_storyline_repo(repo, branch);
",
    // 22: los momentos en que se abrió una revisión y su rama había avanzado, con el
    // commit de cada repositorio: desde ahí se puede ver solo lo nuevo.
    r"
    CREATE TABLE review_revision (
        id              INTEGER PRIMARY KEY,
        review_id       TEXT NOT NULL,
        recorded_at     TEXT NOT NULL,
        heads           TEXT NOT NULL
    );
    CREATE INDEX review_revision_by_review ON review_revision(review_id);
",
    // 23: lo quitado sobre lo que se preguntó («¿por qué se quitó esto?»): ya no
    // está en el fichero, así que se guarda con la pregunta para enseñarlo.
    r"
    ALTER TABLE code_question ADD COLUMN removed TEXT NOT NULL DEFAULT '';
",
    // 24: lo que no cuadra entre el guion de una tarea y su código, según el
    // modelo revisor; input_hash dice si el cambio sigue siendo el mismo.
    r"
    CREATE TABLE review_audit (
        review_id       TEXT PRIMARY KEY,
        recorded_at     TEXT NOT NULL,
        model           TEXT NOT NULL,
        input_hash      TEXT NOT NULL,
        findings        TEXT NOT NULL
    );
",
    // 25: explicaciones a fondo de un trozo de código («Profundizar aquí») y
    // guías de un símbolo entero. code_hash dice si el código sigue igual: si
    // cambia, la explicación se rehace en vez de mostrar una que ya no vale.
    r"
    CREATE TABLE code_explanation (
        id              INTEGER PRIMARY KEY,
        path            TEXT NOT NULL,
        kind            TEXT NOT NULL,
        symbol          TEXT,
        start_line      INTEGER NOT NULL,
        end_line        INTEGER NOT NULL,
        quote           TEXT NOT NULL,
        code_hash       TEXT NOT NULL,
        content         TEXT NOT NULL,
        model           TEXT NOT NULL,
        created_at      TEXT NOT NULL
    );
    CREATE INDEX code_explanation_by_path ON code_explanation(path, kind);
",
    // 26: el recorrido guiado de una revisión (un caso que se sigue por el código
    // en orden de ejecución); input_hash dice si el cambio sigue siendo el mismo.
    r"
    CREATE TABLE review_walkthrough (
        review_id       TEXT PRIMARY KEY,
        recorded_at     TEXT NOT NULL,
        model           TEXT NOT NULL,
        input_hash      TEXT NOT NULL,
        content         TEXT NOT NULL
    );
",
    // 27: el recorrido guiado que cuenta el agente (huella_walkthrough), anclado
    // a ficheros y símbolos: vale para cualquier revisión que tenga esas paradas.
    r"
    CREATE TABLE declared_walkthrough (
        id              INTEGER PRIMARY KEY,
        recorded_at     TEXT NOT NULL,
        content         TEXT NOT NULL
    );
",
    // 28: lo que la persona comprobó que entiende: sus respuestas a las preguntas
    // de cada revisión y, de los términos que aparecían, cuántas veces los supo.
    r"
    CREATE TABLE learning_check (
        review_id       TEXT NOT NULL,
        question        TEXT NOT NULL,
        verdict         TEXT NOT NULL,
        answered_at     TEXT NOT NULL,
        PRIMARY KEY (review_id, question)
    );
    CREATE TABLE learning_term (
        term            TEXT PRIMARY KEY,
        meaning         TEXT NOT NULL,
        known           INTEGER NOT NULL DEFAULT 0,
        missed          INTEGER NOT NULL DEFAULT 0,
        last_at         TEXT NOT NULL
    );
",
    // 29: lo que el hook de fin de turno ya pidió al agente que registrara: cada
    // paso por su contenido y el guion por el commit de su rama, para pedirlo
    // una sola vez y no insistir si el agente dice que no hay nada que contar.
    r"
    CREATE TABLE record_request (
        session_id      TEXT NOT NULL,
        item            TEXT NOT NULL,
        fingerprint     TEXT NOT NULL,
        requested_at    TEXT NOT NULL,
        PRIMARY KEY (session_id, item)
    );
",
    // 30: lo que la persona dice que entiende de cada paso (aparte del
    // veredicto: se puede aprobar algo que no se entiende del todo, y conviene
    // saberlo) y su explicación de la revisión con sus palabras.
    r"
    CREATE TABLE review_understanding (
        review_id       TEXT NOT NULL,
        step_key        TEXT NOT NULL,
        content_hash    TEXT NOT NULL,
        state           TEXT NOT NULL,
        updated_at      TEXT NOT NULL,
        PRIMARY KEY (review_id, step_key)
    );
    CREATE TABLE review_explanation (
        review_id       TEXT PRIMARY KEY,
        text            TEXT NOT NULL,
        skipped         TEXT,
        created_at      TEXT NOT NULL
    );
",
    // 31: cuánto tiempo se pasa en cada momento de «Comprender», en local: para
    // saber qué ayuda de verdad a entender y qué sobra.
    r"
    CREATE TABLE review_time (
        review_id       TEXT NOT NULL,
        moment          TEXT NOT NULL,
        seconds         INTEGER NOT NULL,
        PRIMARY KEY (review_id, moment)
    );
",
];

/// Lo que no cuadra entre un guion y su código, guardado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAudit {
    pub recorded_at: String,
    pub model: String,
    pub input_hash: String,
    /// Los hallazgos, en JSON.
    pub findings: String,
}

/// El recorrido guiado de una revisión, tal como se guardó.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredWalkthrough {
    pub recorded_at: String,
    pub model: String,
    pub input_hash: String,
    /// El recorrido, en JSON.
    pub content: String,
}

/// Un momento guardado de una revisión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRevision {
    pub id: i64,
    pub recorded_at: String,
    /// El commit de cada repositorio, en JSON.
    pub heads: String,
}

fn task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        key: row.get(0)?,
        title: row.get(1)?,
        description: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
        branch: row.get(5)?,
    })
}

/// Edición ya anclada, lista para guardar.
pub struct IndexedEdit<'a> {
    pub edit: &'a FileEdit,
    /// Ruta absoluta y normalizada con la que se consultará después.
    pub path: &'a str,
    pub outcome: &'a AnchorOutcome,
    pub changed_lines: &'a [(usize, usize)],
}

/// Qué papel tuvo un símbolo en una edición.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolRole {
    Touched,
    Removed,
}

/// Una edición que tocó un símbolo, con su contexto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub edit_id: String,
    pub session_id: String,
    pub at: Option<String>,
    pub role: SymbolRole,
    pub kind: String,
    pub confidence: Option<String>,
    /// Hash del cuerpo del símbolo justo después de esa edición.
    pub body_hash: String,
    /// Hash de su forma sin el nombre, si se conoce.
    pub shape_hash: Option<String>,
    pub context: EditContext,
}

/// Último estado conocido de un símbolo anclado en una ruta: lo que dejó la
/// última edición que lo tocó o lo borró.
#[derive(Debug, Clone, PartialEq)]
pub struct AnchorState {
    pub path: String,
    pub qualified_name: String,
    pub role: SymbolRole,
    pub edit_id: String,
    pub at: Option<String>,
    /// Vacía en ediciones indexadas antes de existir y sin transcripción.
    pub fingerprint: Fingerprint,
}

/// Resumen de la historia de un símbolo para mostrarlo sobre él.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolActivity {
    pub edits: usize,
    pub sessions: usize,
    pub last_at: Option<String>,
}

/// Decisión extraída de una sesión, lista para guardar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDecision {
    pub title: String,
    pub decision: String,
    pub rationale: String,
    pub alternatives: Vec<String>,
    pub entities: Vec<String>,
    /// `accepted`, `proposed`, `rejected` o `superseded`.
    pub status: String,
    /// Título de la decisión de la misma sesión que esta reemplaza, o vacío.
    pub supersedes: String,
    /// `user`, `project` o `path`.
    pub scope: String,
    /// Carpeta o fichero si `scope` es `path`.
    pub scope_path: Option<String>,
    /// Ids estables de decisiones de otras sesiones que esta reemplaza.
    pub replaces: Vec<String>,
}

/// Lote de decisiones de una sesión con el contexto de dónde salen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDecisions<'a> {
    pub session_id: &'a str,
    /// Proyecto (directorio de la sesión normalizado).
    pub project: Option<&'a str>,
    pub extractor: &'a str,
    /// Mensajes del diálogo cuando se extrajo: si crece, hay que volver a extraer.
    pub turns: usize,
    pub decided_at: Option<&'a str>,
    pub decisions: &'a [NewDecision],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDecision {
    pub id: i64,
    /// Id estable: sobrevive a volver a extraer la sesión.
    pub uid: String,
    pub scope: String,
    pub scope_path: Option<String>,
    /// El estado lo fijó la persona a mano.
    pub overridden: bool,
    pub session_id: String,
    pub project: Option<String>,
    pub title: String,
    pub decision: String,
    pub rationale: String,
    pub alternatives: Vec<String>,
    pub entities: Vec<String>,
    pub status: String,
    pub superseded_by: Option<String>,
    pub decided_at: Option<String>,
    pub extractor: String,
}

/// Qué le parece a la persona un paso de la revisión.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Revisado y correcto.
    Ok,
    /// Hay que cambiarlo (los comentarios dicen cómo).
    Change,
    /// Hay que deshacerlo.
    Discard,
}

impl Verdict {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Change => "change",
            Self::Discard => "discard",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "ok" => Some(Self::Ok),
            "change" => Some(Self::Change),
            "discard" => Some(Self::Discard),
            _ => None,
        }
    }
}

/// Veredicto de un paso con el contenido que se vio al darlo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepVerdict {
    pub content_hash: String,
    pub verdict: Verdict,
}

/// Estado de una sesión en la bandeja de revisión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewState {
    pub session_id: String,
    /// `in_review`, `changes_requested` o `approved`; sin fila, pendiente.
    pub status: String,
    /// Pasos la última vez que se abrió la revisión.
    pub steps: Option<usize>,
    /// Pasos con veredicto (con el contenido que tuvieran entonces).
    pub reviewed: usize,
    pub open_comments: usize,
    pub updated_at: String,
}

/// Comentario de la persona sobre un paso, para que el agente lo corrija.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewComment {
    pub id: i64,
    pub session_id: String,
    pub step_key: String,
    pub path: String,
    pub symbol: Option<String>,
    /// La línea del cambio a la que se refiere, si se eligió una.
    pub quote: Option<String>,
    pub body: String,
    /// `open`, `resolved` o `dismissed`.
    pub status: String,
    pub created_at: String,
    pub resolved_at: Option<String>,
    pub resolution: Option<String>,
}

/// Comentario nuevo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewComment<'a> {
    pub session_id: &'a str,
    pub step_key: &'a str,
    pub path: &'a str,
    pub symbol: Option<&'a str>,
    pub quote: Option<&'a str>,
    pub body: &'a str,
}

/// Pregunta hecha a la sesión y su respuesta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewQuestion {
    pub id: i64,
    pub session_id: String,
    pub step_key: Option<String>,
    pub question: String,
    pub answer: String,
    pub model: String,
    pub created_at: String,
}

/// Pregunta sobre un trozo de código y su respuesta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeQuestion {
    pub id: i64,
    pub path: String,
    /// Líneas (1-based, inclusivas) cuando se preguntó.
    pub start_line: usize,
    pub end_line: usize,
    /// El código seleccionado: sirve para volver a encontrarlo si se mueve.
    pub quote: String,
    pub question: String,
    pub answer: String,
    pub model: String,
    pub created_at: String,
    /// Las líneas quitadas sobre las que se preguntó; vacío si no hay.
    pub removed: String,
}

/// Explicación a fondo de un trozo de código o guía de un símbolo entero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeExplanation {
    pub id: i64,
    pub path: String,
    /// `walk` (recorrido), `rules` (reglas), `symbol` (guía de un símbolo) o
    /// `method` (resumen de un método, para la guía de su clase).
    pub kind: String,
    /// El símbolo explicado entero, si lo es.
    pub symbol: Option<String>,
    /// Líneas (1-based, inclusivas) cuando se explicó.
    pub start_line: usize,
    pub end_line: usize,
    /// El código explicado: sirve para volver a encontrarlo si se mueve.
    pub quote: String,
    /// Hash del código explicado: si cambia, la explicación ya no vale.
    pub code_hash: String,
    /// La explicación, en JSON (su forma depende de `kind`).
    pub content: String,
    pub model: String,
    pub created_at: String,
}

/// Explicación a fondo por guardar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewCodeExplanation<'a> {
    pub path: &'a str,
    pub kind: &'a str,
    pub symbol: Option<&'a str>,
    pub start_line: usize,
    pub end_line: usize,
    pub quote: &'a str,
    pub code_hash: &'a str,
    pub content: &'a str,
    pub model: &'a str,
}

/// Lo que se guarda de una pregunta nueva sobre código.
#[derive(Debug, Clone, Copy)]
pub struct NewCodeQuestion<'a> {
    pub path: &'a str,
    pub start_line: usize,
    pub end_line: usize,
    pub quote: &'a str,
    pub question: &'a str,
    pub answer: &'a str,
    pub model: &'a str,
    /// Las líneas quitadas sobre las que se pregunta; vacío si no hay.
    pub removed: &'a str,
}

/// Worktree de git con el estado previo de la sesión en un commit y su
/// resultado como cambios sin commitear, para revisarla con las herramientas
/// de git del editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewWorkspace {
    pub session_id: String,
    pub repo: String,
    pub path: String,
    pub branch: String,
}

/// Narración de un turno generada por un modelo, con el hash de lo que se le
/// envió para saber si sigue vigente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredNarration {
    pub input_hash: String,
    pub model: String,
    /// JSON tal como lo devolvió el modelo.
    pub narration: String,
}

/// Guía de un paso generada por un modelo, con las comprobaciones marcadas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredGuide {
    pub input_hash: String,
    pub model: String,
    /// JSON tal como lo devolvió el modelo.
    pub guide: String,
    /// Índices de las comprobaciones que la persona dio por hechas.
    pub checked: Vec<usize>,
}

/// Una alternativa que el agente descartó.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Alternative {
    pub option: String,
    pub why_not: String,
}

/// Lo que el agente declaró sobre un trozo de código al escribirlo.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Declaration {
    pub id: i64,
    pub recorded_at: String,
    /// Ruta normalizada del fichero.
    pub path: String,
    /// Símbolo al que se ancla, si se encontró.
    pub symbol: Option<String>,
    pub start_line: usize,
    pub end_line: usize,
    /// El texto anclado cuando se declaró.
    pub snapshot: String,
    pub repo: Option<String>,
    pub branch: Option<String>,
    /// `decision`, `assumption`, `unverified` o `risk`.
    pub kind: String,
    /// Qué se hizo y por qué.
    pub summary: String,
    /// Cómo funciona el código, si no es obvio.
    pub how: Option<String>,
    pub alternatives: Vec<Alternative>,
    pub assumptions: Vec<String>,
    pub unverified: Vec<String>,
    /// `high`, `medium` o `low`.
    pub confidence: Option<String>,
    /// Qué debería mirar quien revise.
    pub review_hint: Option<String>,
}

/// Una tarea: lo que se pidió (pegado de JIRA o de donde sea).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub key: String,
    pub title: Option<String>,
    pub description: String,
    /// Nombre de la rama en todos sus repositorios, si no lleva la clave.
    pub branch: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// La rama de un repositorio que implementa una tarea.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRepo {
    /// Raíz del repositorio.
    pub repo: String,
    pub branch: String,
    /// Rama a la que se va a mergear; `None` hasta que se elige.
    pub target: Option<String>,
}

/// Guion de una revisión tal como lo devolvió el modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredStoryline {
    pub input_hash: String,
    pub model: String,
    /// JSON tal como lo devolvió el modelo.
    pub storyline: String,
}

/// Un guion declarado por el agente, tal como se guardó (JSON).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredStoryline {
    pub id: i64,
    pub recorded_at: String,
    pub storyline: String,
}

/// Recuento de lo obligatorio de una sesión en su último punto de control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredCheckpoint {
    pub must_total: usize,
    pub must_pending: usize,
}

/// Cobertura de la petición de un turno, tal como la devolvió el modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCoverage {
    pub input_hash: String,
    pub model: String,
    /// JSON tal como lo devolvió el modelo.
    pub coverage: String,
}

/// Resumen de una sesión para elegir qué revisar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    /// `claude-code`, `copilot`, `copilot-cli`, `codex`…
    pub agent: String,
    pub first_at: Option<String>,
    pub last_at: Option<String>,
    pub edits: usize,
    pub files: usize,
}

/// Qué buscar en la memoria.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    /// Solo lo de este proyecto (ruta absoluta).
    pub project: Option<String>,
    pub limit: usize,
    /// Incluir decisiones reemplazadas, rechazadas o solo propuestas.
    pub include_inactive: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SearchHit {
    /// Una petición de una sesión, con lo que tocó.
    Request {
        session_id: String,
        at: Option<String>,
        prompt: Option<String>,
        /// Fragmento con las palabras buscadas marcadas con `[` `]`.
        snippet: String,
        paths: Vec<String>,
        symbols: Vec<HitSymbol>,
        edits: usize,
        score: f64,
        found_by: FoundBy,
    },
    Decision {
        decision: Box<StoredDecision>,
        snippet: String,
        score: f64,
        found_by: FoundBy,
    },
}

/// Un símbolo que tocó una petición, con su fichero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitSymbol {
    pub path: String,
    pub name: String,
}

/// Qué búsqueda encontró un resultado.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FoundBy {
    #[default]
    Words,
    Meaning,
    Both,
}

impl SearchHit {
    #[must_use]
    pub fn score(&self) -> f64 {
        match self {
            Self::Request { score, .. } | Self::Decision { score, .. } => *score,
        }
    }
}

/// Vector de la consulta para mezclar la búsqueda por significado.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SemanticQuery<'a> {
    /// Modelo con el que se calculó (solo se compara con vectores suyos).
    pub model: &'a str,
    pub vector: &'a [f32],
}

/// Texto de la memoria que aún no tiene vector con un modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEmbedding {
    pub key: String,
    pub text: String,
    pub text_hash: String,
}

/// Qué decisiones listar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecisionFilter {
    pub entity: Option<String>,
    /// Las del proyecto y las de la persona (alcance `user`), que valen en todos.
    pub project: Option<String>,
    /// Solo las de este alcance.
    pub scope: Option<String>,
    /// Incluir las reemplazadas, rechazadas y solo propuestas.
    pub include_inactive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreStats {
    pub transcripts: usize,
    pub sessions: usize,
    pub edits: usize,
    pub anchored_symbols: usize,
}

pub struct Store {
    conn: Connection,
}

/// Versión de esquema de un fichero frente a la de este binario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaStatus {
    pub found: i64,
    pub supported: i64,
}

impl SchemaStatus {
    /// Abrirlo con este binario aplicará migraciones.
    #[must_use]
    pub fn needs_migration(self) -> bool {
        self.found < self.supported
    }

    /// Lo escribió un binario más nuevo: este no lo puede abrir.
    #[must_use]
    pub fn is_newer(self) -> bool {
        self.found > self.supported
    }
}

impl Store {
    /// Abre (o crea) la base de datos y aplica las migraciones pendientes.
    ///
    /// # Errors
    /// Si el fichero no se puede crear o abrir, o su esquema es más nuevo que
    /// el de este binario.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|source| StoreError::CreateDir { path: parent.display().to_string(), source })?;
        }
        Self::init(Connection::open(path)?)
    }

    /// Versión de esquema del fichero y la que entiende este binario, sin
    /// abrirlo para escribir ni migrarlo; `None` si el fichero no existe.
    ///
    /// # Errors
    /// Si el fichero existe pero SQLite no puede leerlo.
    pub fn schema_status(path: &Path) -> Result<Option<SchemaStatus>> {
        if !path.exists() {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let found: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let supported = supported_schema();
        Ok(Some(SchemaStatus { found, supported }))
    }

    /// Copia coherente del fichero en `dest` (aunque otro proceso lo esté
    /// usando), para guardarla antes de una migración.
    ///
    /// # Errors
    /// Si no se puede leer el original o `dest` ya existe.
    pub fn backup(path: &Path, dest: &Path) -> Result<()> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.execute("VACUUM INTO ?1", [dest.to_string_lossy()])?;
        Ok(())
    }

    /// Base de datos en memoria, para tests.
    ///
    /// # Errors
    /// Si SQLite no puede inicializarla.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        // WAL: el servidor del editor puede leer mientras otro proceso indexa.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<()> {
        let supported = supported_schema();
        let current: i64 = self.conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if current > supported {
            return Err(StoreError::NewerSchema { found: current, supported });
        }
        let tx = self.conn.transaction()?;
        for (version, sql) in (1..).zip(MIGRATIONS).skip(usize::try_from(current).unwrap_or_default()) {
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", version)?;
        }
        tx.commit()?;
        self.backfill_own_names()?;
        self.redact_stored()?;
        self.backfill_edit_search()?;
        self.backfill_decision_uids()
    }

    /// Id estable de las decisiones guardadas antes de existir.
    fn backfill_decision_uids(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut select = tx.prepare("SELECT id, session_id, title FROM decision WHERE uid IS NULL")?;
            let pending: Vec<(i64, String, String)> = select
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut update = tx.prepare("UPDATE decision SET uid = ?2 WHERE id = ?1")?;
            for (id, session_id, title) in &pending {
                update.execute(params![id, decision_uid(session_id, title)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Quita los secretos de lo ya guardado (peticiones, explicaciones,
    /// decisiones, narraciones) si se guardó con reglas de redacción
    /// anteriores. Las ediciones que cambian salen del índice de búsqueda y
    /// [`Store::backfill_edit_search`] las vuelve a indexar ya limpias.
    fn redact_stored(&mut self) -> Result<()> {
        let done: i64 = self
            .conn
            .query_row("SELECT version FROM redaction_state WHERE id = 1", [], |row| row.get(0))
            .optional()?
            .unwrap_or(0);
        if done >= REDACTION_VERSION {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        redact_columns(&tx, "edit", "rowid", &["prompt", "rationale"], Some("edit_fts"))?;
        redact_columns(&tx, "transcript", "rowid", &["prompt", "rationale"], None)?;
        redact_columns(&tx, "decision", "id", &["title", "decision", "rationale", "alternatives"], None)?;
        redact_columns(&tx, "review_narration", "rowid", &["narration"], None)?;
        tx.execute(
            "INSERT INTO redaction_state (id, version) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET version = excluded.version",
            [REDACTION_VERSION],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Indexa para la búsqueda las ediciones guardadas antes de existir.
    fn backfill_edit_search(&mut self) -> Result<()> {
        let missing: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM edit WHERE rowid NOT IN (SELECT rowid FROM edit_fts)",
            [],
            |row| row.get(0),
        )?;
        if missing == 0 {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut select = tx.prepare(
                "SELECT e.rowid, e.path, e.prompt, e.rationale,
                        (SELECT group_concat(s.qualified_name, ' ') FROM edit_symbol s WHERE s.edit_id = e.id)
                 FROM edit e WHERE e.rowid NOT IN (SELECT rowid FROM edit_fts)",
            )?;
            let rows: Vec<PendingSearchRow> = select
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut insert = tx.prepare("INSERT INTO edit_fts (rowid, body, symbols) VALUES (?1, ?2, ?3)")?;
            for (rowid, path, prompt, rationale, symbols) in rows {
                let symbols: Vec<&str> = symbols.as_deref().unwrap_or_default().split(' ').collect();
                let (body, symbols) = search_body(&path, prompt.as_deref(), rationale.as_deref(), &symbols);
                insert.execute(params![rowid, body, symbols])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Nombre propio de los símbolos anclados antes de existir la columna,
    /// también los de transcripciones que ya no están.
    fn backfill_own_names(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut select = tx.prepare("SELECT rowid, qualified_name FROM edit_symbol WHERE own_name IS NULL")?;
            let pending: Vec<(i64, String)> =
                select.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            let mut update = tx.prepare("UPDATE edit_symbol SET own_name = ?2 WHERE rowid = ?1")?;
            for (rowid, qualified_name) in &pending {
                update.execute(params![rowid, own_name(qualified_name)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Hasta dónde se leyó una transcripción.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn cursor(&self, transcript: &str) -> Result<Option<TranscriptCursor>> {
        let cursor = self
            .conn
            .query_row("SELECT offset, prompt, rationale FROM transcript WHERE path = ?1", [transcript], |row| {
                Ok(TranscriptCursor {
                    offset: row.get::<_, i64>(0)?.try_into().unwrap_or_default(),
                    context: EditContext { prompt: row.get(1)?, rationale: row.get(2)? },
                })
            })
            .optional()?;
        Ok(cursor)
    }

    /// Guarda las ediciones nuevas de una transcripción y su cursor en una sola
    /// transacción: o se guarda todo o nada, y el cursor nunca avanza sobre
    /// ediciones perdidas.
    ///
    /// # Errors
    /// Si falla alguna escritura; en ese caso no se guarda nada.
    pub fn save(&mut self, transcript: &str, cursor: &TranscriptCursor, edits: &[IndexedEdit]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for indexed in edits {
            insert_edit(&tx, indexed)?;
        }
        tx.execute(
            "INSERT INTO transcript (path, offset, prompt, rationale) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO UPDATE SET offset = excluded.offset, prompt = excluded.prompt,
                                             rationale = excluded.rationale",
            params![
                transcript,
                i64::try_from(cursor.offset).unwrap_or(i64::MAX),
                cursor.context.prompt,
                cursor.context.rationale
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Ediciones que tocaron o borraron un símbolo, de la más reciente a la más antigua.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn history(&self, path: &str, qualified_name: &str) -> Result<Vec<HistoryEntry>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT e.id, e.session_id, e.at, s.role, e.kind, e.confidence, s.body_hash, e.prompt, e.rationale,
                    s.shape_hash
             FROM edit_symbol s JOIN edit e ON e.id = s.edit_id
             WHERE e.path = ?1 AND s.qualified_name = ?2
             ORDER BY e.at DESC, e.id DESC",
        )?;
        let rows = statement.query_map(params![path, qualified_name], |row| {
            Ok(HistoryEntry {
                edit_id: row.get(0)?,
                session_id: row.get(1)?,
                at: row.get(2)?,
                role: role_from(&row.get::<_, String>(3)?),
                kind: row.get(4)?,
                confidence: row.get(5)?,
                body_hash: row.get(6)?,
                shape_hash: row.get(9)?,
                context: EditContext { prompt: row.get(7)?, rationale: row.get(8)? },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Último estado de cada símbolo anclado en un fichero.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn anchors_in(&self, path: &str) -> Result<Vec<AnchorState>> {
        latest_anchors(&self.conn, "e.path = ?1", &[&path])
    }

    /// Último estado de todos los símbolos anclados.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn all_anchors(&self) -> Result<Vec<AnchorState>> {
        latest_anchors(&self.conn, "1 = 1", &[])
    }

    /// Último estado de los símbolos que alguna vez tuvieron esta forma, en
    /// cualquier fichero.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn anchors_with_shape(&self, shape_hash: &str) -> Result<Vec<AnchorState>> {
        let mut found = latest_anchors(&self.conn, "s.shape_hash = ?1", &[&shape_hash])?;
        // Se filtró por la forma de alguna edición, no necesariamente la última.
        found.retain(|state| state.fingerprint.shape_hash == shape_hash);
        Ok(found)
    }

    /// Último estado de los símbolos cuyo nombre propio (el último tramo del
    /// cualificado) es `name`, en cualquier fichero.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn anchors_named(&self, name: &str) -> Result<Vec<AnchorState>> {
        latest_anchors(&self.conn, "s.own_name = ?1", &[&name])
    }

    /// Último estado de los símbolos de ficheros con este nombre (`user.ts`)
    /// en cualquier carpeta.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn anchors_in_files_named(&self, file_name: &str) -> Result<Vec<AnchorState>> {
        latest_anchors(&self.conn, "(e.path = ?1 OR e.path LIKE '%/' || ?1)", &[&file_name])
    }

    /// Símbolos que borró una edición, con su huella de antes de borrarlos.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn removed_by(&self, edit_id: &str) -> Result<Vec<AnchorState>> {
        latest_anchors(&self.conn, "s.edit_id = ?1 AND s.role = 'removed'", &[&edit_id])
    }

    /// Actividad de cada símbolo de un fichero, por nombre cualificado.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn activity(&self, path: &str) -> Result<HashMap<String, SymbolActivity>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT s.qualified_name, COUNT(DISTINCT e.id), COUNT(DISTINCT e.session_id), MAX(e.at)
             FROM edit_symbol s JOIN edit e ON e.id = s.edit_id
             WHERE e.path = ?1 AND s.role = 'touched'
             GROUP BY s.qualified_name",
        )?;
        let rows = statement.query_map([path], |row| {
            let count = |index| row.get::<_, i64>(index).map(|n| usize::try_from(n).unwrap_or_default());
            Ok((row.get(0)?, SymbolActivity { edits: count(1)?, sessions: count(2)?, last_at: row.get(3)? }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Pasos revisados de una sesión: clave del paso → hash del contenido
    /// que se revisó.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn review_marks(&self, session_id: &str) -> Result<HashMap<String, String>> {
        let mut statement =
            self.conn.prepare_cached("SELECT step_key, content_hash FROM review_mark WHERE session_id = ?1")?;
        let rows = statement.query_map([session_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Marca (o desmarca) un paso como revisado con el contenido que se vio.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_review_mark(&self, session_id: &str, step_key: &str, content_hash: &str, reviewed: bool) -> Result<()> {
        if reviewed {
            self.conn.execute(
                "INSERT INTO review_mark (session_id, step_key, content_hash, reviewed_at)
                 VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
                 ON CONFLICT(session_id, step_key) DO UPDATE SET content_hash = excluded.content_hash,
                                                                 reviewed_at = excluded.reviewed_at",
                params![session_id, step_key, content_hash],
            )?;
        } else {
            self.conn.execute(
                "DELETE FROM review_mark WHERE session_id = ?1 AND step_key = ?2",
                params![session_id, step_key],
            )?;
        }
        Ok(())
    }

    /// Veredicto de cada paso de una sesión.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn review_verdicts(&self, session_id: &str) -> Result<HashMap<String, StepVerdict>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT step_key, content_hash, verdict FROM review_mark WHERE session_id = ?1")?;
        let rows = statement.query_map([session_id], |row| {
            let verdict: String = row.get(2)?;
            Ok((
                row.get(0)?,
                StepVerdict { content_hash: row.get(1)?, verdict: Verdict::parse(&verdict).unwrap_or(Verdict::Ok) },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Da (o quita, con `None`) el veredicto de un paso con el contenido que
    /// se vio. Un veredicto cuenta como revisado.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_step_verdict(
        &self,
        session_id: &str,
        step_key: &str,
        content_hash: &str,
        verdict: Option<Verdict>,
    ) -> Result<()> {
        match verdict {
            Some(verdict) => self.conn.execute(
                "INSERT INTO review_mark (session_id, step_key, content_hash, reviewed_at, verdict)
                 VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?4)
                 ON CONFLICT(session_id, step_key) DO UPDATE SET content_hash = excluded.content_hash,
                     reviewed_at = excluded.reviewed_at, verdict = excluded.verdict",
                params![session_id, step_key, content_hash, verdict.as_str()],
            )?,
            None => self.conn.execute(
                "DELETE FROM review_mark WHERE session_id = ?1 AND step_key = ?2",
                params![session_id, step_key],
            )?,
        };
        Ok(())
    }

    /// Cambia el estado de una sesión en la bandeja (`in_review`,
    /// `changes_requested`, `approved`; `None` la devuelve a pendiente) y
    /// guarda cuántos pasos tiene, si se sabe.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_review_status(&self, session_id: &str, status: Option<&str>, steps: Option<usize>) -> Result<()> {
        let steps = steps.and_then(|n| i64::try_from(n).ok());
        match status {
            Some(status) => self.conn.execute(
                "INSERT INTO review_state (session_id, status, steps, updated_at)
                 VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
                 ON CONFLICT(session_id) DO UPDATE SET status = excluded.status,
                     steps = COALESCE(excluded.steps, review_state.steps), updated_at = excluded.updated_at",
                params![session_id, status, steps],
            )?,
            None => self.conn.execute("DELETE FROM review_state WHERE session_id = ?1", [session_id])?,
        };
        Ok(())
    }

    /// Estado guardado de una sesión en la bandeja; `None` si nunca se cambió.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn review_status(&self, session_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT status FROM review_state WHERE session_id = ?1", [session_id], |row| row.get(0))
            .optional()?)
    }

    /// Guarda cuántos pasos tiene la revisión de una sesión sin cambiar su estado.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn record_review_steps(&self, session_id: &str, steps: usize) -> Result<()> {
        self.conn.execute(
            "UPDATE review_state SET steps = ?2 WHERE session_id = ?1",
            params![session_id, i64::try_from(steps).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    /// Estado de revisión de las sesiones que tienen alguno (las demás están
    /// pendientes), con sus pasos revisados y sus comentarios abiertos.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn review_states(&self) -> Result<HashMap<String, ReviewState>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT s.session_id, COALESCE(r.status, 'in_review'), r.steps, COALESCE(r.updated_at, ''),
                    (SELECT COUNT(*) FROM review_mark m WHERE m.session_id = s.session_id),
                    (SELECT COUNT(*) FROM review_comment c WHERE c.session_id = s.session_id AND c.status = 'open')
             FROM (SELECT session_id FROM review_state
                   UNION SELECT session_id FROM review_mark
                   UNION SELECT session_id FROM review_comment) s
             LEFT JOIN review_state r ON r.session_id = s.session_id",
        )?;
        let rows = statement.query_map([], |row| {
            let count = |index| row.get::<_, i64>(index).map(|n| usize::try_from(n).unwrap_or_default());
            Ok(ReviewState {
                session_id: row.get(0)?,
                status: row.get(1)?,
                steps: row.get::<_, Option<i64>>(2)?.and_then(|n| usize::try_from(n).ok()),
                updated_at: row.get(3)?,
                reviewed: count(4)?,
                open_comments: count(5)?,
            })
        })?;
        rows.map(|row| row.map(|state| (state.session_id.clone(), state)))
            .collect::<rusqlite::Result<_>>()
            .map_err(Into::into)
    }

    /// Añade un comentario abierto y devuelve su id.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn add_comment(&self, comment: &NewComment) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO review_comment (session_id, step_key, path, symbol, quote, body, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
            params![
                comment.session_id,
                comment.step_key,
                comment.path,
                comment.symbol,
                comment.quote,
                redact(comment.body)
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Comentarios de una sesión, del más antiguo al más reciente.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn comments(&self, session_id: &str) -> Result<Vec<ReviewComment>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, session_id, step_key, path, symbol, quote, body, status, created_at, resolved_at, resolution
             FROM review_comment WHERE session_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([session_id], |row| {
            Ok(ReviewComment {
                id: row.get(0)?,
                session_id: row.get(1)?,
                step_key: row.get(2)?,
                path: row.get(3)?,
                symbol: row.get(4)?,
                quote: row.get(5)?,
                body: row.get(6)?,
                status: row.get(7)?,
                created_at: row.get(8)?,
                resolved_at: row.get(9)?,
                resolution: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Cambia el estado de un comentario (`open`, `resolved`, `dismissed`),
    /// con una nota opcional. Devuelve si existía.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_comment_status(&self, id: i64, status: &str, resolution: Option<&str>) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE review_comment SET status = ?2, resolution = ?3,
                 resolved_at = CASE WHEN ?2 = 'open' THEN NULL ELSE strftime('%Y-%m-%dT%H:%M:%SZ', 'now') END
             WHERE id = ?1",
            params![id, status, resolution.map(|r| redact(r).into_owned())],
        )?;
        Ok(changed > 0)
    }

    /// Borra un comentario. Devuelve si existía.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn delete_comment(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM review_comment WHERE id = ?1", [id])? > 0)
    }

    /// Guarda una pregunta a la sesión y su respuesta; devuelve su id.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn add_question(
        &self,
        session_id: &str,
        step_key: Option<&str>,
        question: &str,
        answer: &str,
        model: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO review_question (session_id, step_key, question, answer, model, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
            params![session_id, step_key, redact(question), redact(answer), model],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Guarda una pregunta sobre un trozo de código, redactada.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn add_code_question(&self, new: &NewCodeQuestion<'_>) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO code_question (path, start_line, end_line, quote, question, answer, model, created_at, removed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?8)",
            params![
                new.path,
                i64::try_from(new.start_line).unwrap_or(i64::MAX),
                i64::try_from(new.end_line).unwrap_or(i64::MAX),
                redact(new.quote),
                redact(new.question),
                redact(new.answer),
                new.model,
                redact(new.removed)
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Preguntas sobre el código de un fichero, de la más antigua a la más reciente.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn code_questions(&self, path: &str) -> Result<Vec<CodeQuestion>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, path, start_line, end_line, quote, question, answer, model, created_at, removed
             FROM code_question WHERE path = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([path], |row| {
            let line = |index: usize| row.get::<_, i64>(index).map(|n| usize::try_from(n).unwrap_or_default());
            Ok(CodeQuestion {
                id: row.get(0)?,
                path: row.get(1)?,
                start_line: line(2)?,
                end_line: line(3)?,
                quote: row.get(4)?,
                question: row.get(5)?,
                answer: row.get(6)?,
                model: row.get(7)?,
                created_at: row.get(8)?,
                removed: row.get(9)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Borra una pregunta sobre código.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn delete_code_question(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM code_question WHERE id = ?1", [id])? > 0)
    }

    /// Guarda una explicación a fondo de un trozo de código, redactada. Si ya
    /// había una del mismo tipo sobre el mismo código, la sustituye.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn add_code_explanation(&self, new: &NewCodeExplanation<'_>) -> Result<i64> {
        self.conn.execute(
            "DELETE FROM code_explanation WHERE path = ?1 AND kind = ?2 AND code_hash = ?3",
            params![new.path, new.kind, new.code_hash],
        )?;
        self.conn.execute(
            "INSERT INTO code_explanation (path, kind, symbol, start_line, end_line, quote, code_hash, content, model, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
            params![
                new.path,
                new.kind,
                new.symbol,
                i64::try_from(new.start_line).unwrap_or(i64::MAX),
                i64::try_from(new.end_line).unwrap_or(i64::MAX),
                redact(new.quote),
                new.code_hash,
                redact(new.content),
                new.model
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Explicaciones a fondo del código de un fichero, de la más antigua a la más reciente.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn code_explanations(&self, path: &str) -> Result<Vec<CodeExplanation>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, path, kind, symbol, start_line, end_line, quote, code_hash, content, model, created_at
             FROM code_explanation WHERE path = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([path], |row| {
            let line = |index: usize| row.get::<_, i64>(index).map(|n| usize::try_from(n).unwrap_or_default());
            Ok(CodeExplanation {
                id: row.get(0)?,
                path: row.get(1)?,
                kind: row.get(2)?,
                symbol: row.get(3)?,
                start_line: line(4)?,
                end_line: line(5)?,
                quote: row.get(6)?,
                code_hash: row.get(7)?,
                content: row.get(8)?,
                model: row.get(9)?,
                created_at: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// La explicación de ese tipo sobre exactamente ese código, si la hay.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn code_explanation_for(&self, path: &str, kind: &str, code_hash: &str) -> Result<Option<CodeExplanation>> {
        Ok(self
            .code_explanations(path)?
            .into_iter()
            .rev()
            .find(|explanation| explanation.kind == kind && explanation.code_hash == code_hash))
    }

    /// Borra una explicación a fondo.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn delete_code_explanation(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM code_explanation WHERE id = ?1", [id])? > 0)
    }

    /// Borra una conversación: la de un paso o, sin él, la general.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn delete_questions(&self, session_id: &str, step_key: Option<&str>) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM review_question WHERE session_id = ?1 AND step_key IS ?2",
            params![session_id, step_key],
        )?)
    }

    /// Preguntas hechas a una sesión, de la más antigua a la más reciente.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn questions(&self, session_id: &str) -> Result<Vec<ReviewQuestion>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, session_id, step_key, question, answer, model, created_at
             FROM review_question WHERE session_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([session_id], |row| {
            Ok(ReviewQuestion {
                id: row.get(0)?,
                session_id: row.get(1)?,
                step_key: row.get(2)?,
                question: row.get(3)?,
                answer: row.get(4)?,
                model: row.get(5)?,
                created_at: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Ediciones de cualquier sesión posteriores a `since` en estos ficheros:
    /// lo que se hizo después de comentar una revisión. Devuelve, por
    /// sesión, sus ficheros tocados y la fecha de la última edición.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn edits_after(&self, since: &str, paths: &[String]) -> Result<Vec<(String, Vec<String>, String)>> {
        let mut by_session: std::collections::BTreeMap<String, (Vec<String>, String)> =
            std::collections::BTreeMap::new();
        let mut statement = self
            .conn
            .prepare_cached("SELECT session_id, path, at FROM edit WHERE path = ?1 AND at > ?2 ORDER BY at")?;
        for path in paths {
            let rows = statement.query_map(params![path, since], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })?;
            for row in rows {
                let (session, path, at) = row?;
                let entry = by_session.entry(session).or_default();
                if !entry.0.contains(&path) {
                    entry.0.push(path);
                }
                if at > entry.1 {
                    entry.1 = at;
                }
            }
        }
        Ok(by_session.into_iter().map(|(session, (paths, at))| (session, paths, at)).collect())
    }

    /// Worktree de git preparado para revisar una sesión en el editor.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn review_workspace(&self, session_id: &str) -> Result<Option<ReviewWorkspace>> {
        let found = self
            .conn
            .query_row(
                "SELECT session_id, repo, path, branch FROM review_workspace WHERE session_id = ?1",
                [session_id],
                |row| {
                    Ok(ReviewWorkspace {
                        session_id: row.get(0)?,
                        repo: row.get(1)?,
                        path: row.get(2)?,
                        branch: row.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(found)
    }

    /// # Errors
    /// Si falla la escritura.
    pub fn save_review_workspace(&self, workspace: &ReviewWorkspace) -> Result<()> {
        self.conn.execute(
            "INSERT INTO review_workspace (session_id, repo, path, branch, created_at)
             VALUES (?1, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
             ON CONFLICT(session_id) DO UPDATE SET repo = excluded.repo, path = excluded.path, branch = excluded.branch",
            params![workspace.session_id, workspace.repo, workspace.path, workspace.branch],
        )?;
        Ok(())
    }

    /// # Errors
    /// Si falla la escritura.
    pub fn delete_review_workspace(&self, session_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM review_workspace WHERE session_id = ?1", [session_id])?;
        Ok(())
    }

    /// Sesión que se está revisando: el editor muestra sus pasos pendientes.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn active_review(&self) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT session_id FROM review_active WHERE id = 1", [], |row| row.get(0)).optional()?)
    }

    /// Fija (o quita, con `None`) la sesión que se está revisando.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_active_review(&self, session_id: Option<&str>) -> Result<()> {
        match session_id {
            Some(session) => self.conn.execute(
                "INSERT INTO review_active (id, session_id, started_at)
                 VALUES (1, ?1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
                 ON CONFLICT(id) DO UPDATE SET session_id = excluded.session_id, started_at = excluded.started_at",
                [session],
            )?,
            None => self.conn.execute("DELETE FROM review_active", [])?,
        };
        Ok(())
    }

    /// Narraciones guardadas de una sesión, por turno.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn narrations(&self, session_id: &str) -> Result<HashMap<usize, StoredNarration>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT turn, input_hash, model, narration FROM review_narration WHERE session_id = ?1")?;
        let rows = statement.query_map([session_id], |row| {
            let turn: i64 = row.get(0)?;
            Ok((
                usize::try_from(turn).unwrap_or_default(),
                StoredNarration { input_hash: row.get(1)?, model: row.get(2)?, narration: row.get(3)? },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Guarda (o sustituye) la narración de un turno.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_narration(&self, session_id: &str, turn: usize, stored: &StoredNarration) -> Result<()> {
        self.conn.execute(
            "INSERT INTO review_narration (session_id, turn, input_hash, model, narration, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
             ON CONFLICT(session_id, turn) DO UPDATE SET input_hash = excluded.input_hash, model = excluded.model,
                 narration = excluded.narration, created_at = excluded.created_at",
            params![
                session_id,
                i64::try_from(turn).unwrap_or(i64::MAX),
                stored.input_hash,
                stored.model,
                stored.narration
            ],
        )?;
        Ok(())
    }

    /// Guías guardadas de una sesión, por clave de paso.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn guides(&self, session_id: &str) -> Result<HashMap<String, StoredGuide>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT step_key, input_hash, model, guide, checked FROM review_guide WHERE session_id = ?1",
        )?;
        let rows = statement.query_map([session_id], |row| {
            let checked: String = row.get(4)?;
            Ok((
                row.get(0)?,
                StoredGuide {
                    input_hash: row.get(1)?,
                    model: row.get(2)?,
                    guide: row.get(3)?,
                    checked: serde_json::from_str(&checked).unwrap_or_default(),
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Guarda (o sustituye) la guía de un paso. Una guía nueva empieza sin
    /// comprobaciones marcadas: las de la anterior hablaban de otro texto.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_guide(
        &self,
        session_id: &str,
        step_key: &str,
        input_hash: &str,
        model: &str,
        guide: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO review_guide (session_id, step_key, input_hash, model, guide, checked, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, '[]', strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
             ON CONFLICT(session_id, step_key) DO UPDATE SET input_hash = excluded.input_hash, model = excluded.model,
                 guide = excluded.guide, checked = '[]', created_at = excluded.created_at",
            params![session_id, step_key, input_hash, model, guide],
        )?;
        Ok(())
    }

    /// Marca o desmarca una comprobación de la guía de un paso. Devuelve
    /// `false` si el paso no tiene guía.
    ///
    /// # Errors
    /// Si falla la base de datos.
    pub fn set_guide_check(&self, session_id: &str, step_key: &str, index: usize, done: bool) -> Result<bool> {
        let Some(mut checked) = self
            .conn
            .query_row(
                "SELECT checked FROM review_guide WHERE session_id = ?1 AND step_key = ?2",
                params![session_id, step_key],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|text| serde_json::from_str::<Vec<usize>>(&text).unwrap_or_default())
        else {
            return Ok(false);
        };
        checked.retain(|&i| i != index);
        if done {
            checked.push(index);
            checked.sort_unstable();
        }
        self.conn.execute(
            "UPDATE review_guide SET checked = ?3 WHERE session_id = ?1 AND step_key = ?2",
            params![session_id, step_key, serde_json::to_string(&checked).unwrap_or_else(|_| "[]".into())],
        )?;
        Ok(true)
    }

    /// Guarda una declaración (redactada) y devuelve su id. `id` y
    /// `recorded_at` de la entrada se ignoran.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn add_declaration(&self, entry: &Declaration) -> Result<i64> {
        let list = |items: &[String]| {
            serde_json::to_string(&items.iter().map(|item| redact(item).into_owned()).collect::<Vec<_>>())
                .unwrap_or_else(|_| "[]".into())
        };
        let alternatives: Vec<Alternative> = entry
            .alternatives
            .iter()
            .map(|alt| Alternative {
                option: redact(&alt.option).into_owned(),
                why_not: redact(&alt.why_not).into_owned(),
            })
            .collect();
        let optional = |text: &Option<String>| text.as_deref().map(|text| redact(text).into_owned());
        self.conn.execute(
            "INSERT INTO declaration (recorded_at, path, symbol, start_line, end_line, snapshot, repo, branch, kind,
                 summary, how, alternatives, assumptions, unverified, confidence, review_hint)
             VALUES (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                entry.path,
                entry.symbol,
                i64::try_from(entry.start_line).unwrap_or(i64::MAX),
                i64::try_from(entry.end_line).unwrap_or(i64::MAX),
                redact(&entry.snapshot),
                entry.repo,
                entry.branch,
                entry.kind,
                redact(&entry.summary),
                optional(&entry.how),
                serde_json::to_string(&alternatives).unwrap_or_else(|_| "[]".into()),
                list(&entry.assumptions),
                list(&entry.unverified),
                entry.confidence,
                optional(&entry.review_hint),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Declaraciones sobre un fichero, la más reciente primero.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn declarations(&self, path: &str) -> Result<Vec<Declaration>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, recorded_at, path, symbol, start_line, end_line, snapshot, repo, branch, kind, summary, how,
                    alternatives, assumptions, unverified, confidence, review_hint
             FROM declaration WHERE path = ?1 ORDER BY recorded_at DESC, id DESC",
        )?;
        let rows = statement.query_map([path], |row| {
            let line = |index: usize| -> rusqlite::Result<usize> {
                Ok(usize::try_from(row.get::<_, i64>(index)?).unwrap_or_default())
            };
            let json = |index: usize| -> rusqlite::Result<String> { row.get(index) };
            Ok(Declaration {
                id: row.get(0)?,
                recorded_at: row.get(1)?,
                path: row.get(2)?,
                symbol: row.get(3)?,
                start_line: line(4)?,
                end_line: line(5)?,
                snapshot: row.get(6)?,
                repo: row.get(7)?,
                branch: row.get(8)?,
                kind: row.get(9)?,
                summary: row.get(10)?,
                how: row.get(11)?,
                alternatives: serde_json::from_str(&json(12)?).unwrap_or_default(),
                assumptions: serde_json::from_str(&json(13)?).unwrap_or_default(),
                unverified: serde_json::from_str(&json(14)?).unwrap_or_default(),
                confidence: row.get(15)?,
                review_hint: row.get(16)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Crea la tarea o actualiza su título y su descripción.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_task(&self, key: &str, title: Option<&str>, description: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO task (key, title, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
             ON CONFLICT(key) DO UPDATE SET title = excluded.title, description = excluded.description,
                 updated_at = excluded.updated_at",
            params![key, title, redact(description)],
        )?;
        Ok(())
    }

    /// # Errors
    /// Si falla la consulta.
    pub fn task(&self, key: &str) -> Result<Option<Task>> {
        Ok(self
            .conn
            .query_row(
                "SELECT key, title, description, created_at, updated_at, branch FROM task WHERE key = ?1",
                [key],
                task_row,
            )
            .optional()?)
    }

    /// Tareas, la más reciente primero.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn tasks(&self) -> Result<Vec<Task>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT key, title, description, created_at, updated_at, branch FROM task ORDER BY updated_at DESC, key",
        )?;
        let rows = statement.query_map([], task_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Fija (o quita) la rama de la tarea.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_task_branch(&self, key: &str, branch: Option<&str>) -> Result<()> {
        self.conn.execute("UPDATE task SET branch = ?2 WHERE key = ?1", params![key, branch])?;
        Ok(())
    }

    /// Borra la tarea y sus repositorios. Devuelve si existía.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn delete_task(&self, key: &str) -> Result<bool> {
        self.conn.execute("DELETE FROM task_repo WHERE task_key = ?1", [key])?;
        Ok(self.conn.execute("DELETE FROM task WHERE key = ?1", [key])? > 0)
    }

    /// Añade un repositorio a la tarea o cambia su rama y su destino.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_task_repo(&self, key: &str, repo: &TaskRepo) -> Result<()> {
        self.conn.execute(
            "INSERT INTO task_repo (task_key, repo, branch, target) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(task_key, repo) DO UPDATE SET branch = excluded.branch, target = excluded.target",
            params![key, repo.repo, repo.branch, repo.target],
        )?;
        self.conn
            .execute("UPDATE task SET updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') WHERE key = ?1", [key])?;
        Ok(())
    }

    /// Quita un repositorio de la tarea. Devuelve si estaba.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn remove_task_repo(&self, key: &str, repo: &str) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM task_repo WHERE task_key = ?1 AND repo = ?2", [key, repo])? > 0)
    }

    /// Repositorios de la tarea, por ruta.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn task_repos(&self, key: &str) -> Result<Vec<TaskRepo>> {
        let mut statement =
            self.conn.prepare_cached("SELECT repo, branch, target FROM task_repo WHERE task_key = ?1 ORDER BY repo")?;
        let rows = statement
            .query_map([key], |row| Ok(TaskRepo { repo: row.get(0)?, branch: row.get(1)?, target: row.get(2)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// # Errors
    /// Si falla la consulta.
    pub fn storyline(&self, review_id: &str) -> Result<Option<StoredStoryline>> {
        Ok(self
            .conn
            .query_row(
                "SELECT input_hash, model, storyline FROM review_storyline WHERE review_id = ?1",
                [review_id],
                |row| Ok(StoredStoryline { input_hash: row.get(0)?, model: row.get(1)?, storyline: row.get(2)? }),
            )
            .optional()?)
    }

    /// Guarda (o sustituye) el guion de una revisión.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_storyline(&self, review_id: &str, stored: &StoredStoryline) -> Result<()> {
        self.conn.execute(
            "INSERT INTO review_storyline (review_id, input_hash, model, storyline, created_at)
             VALUES (?1, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
             ON CONFLICT(review_id) DO UPDATE SET input_hash = excluded.input_hash, model = excluded.model,
                 storyline = excluded.storyline, created_at = excluded.created_at",
            params![review_id, stored.input_hash, stored.model, stored.storyline],
        )?;
        Ok(())
    }

    /// Guarda lo que no cuadra entre el guion y el código (en JSON), sustituyendo
    /// lo anterior de esa revisión.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_audit(&self, review_id: &str, model: &str, input_hash: &str, findings: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO review_audit (review_id, recorded_at, model, input_hash, findings)
             VALUES (?1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?2, ?3, ?4)
             ON CONFLICT(review_id) DO UPDATE SET recorded_at = excluded.recorded_at, model = excluded.model,
                 input_hash = excluded.input_hash, findings = excluded.findings",
            params![review_id, model, input_hash, redact(findings)],
        )?;
        Ok(())
    }

    /// Guarda el recorrido guiado de una revisión (en JSON), sustituyendo el anterior.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_walkthrough(&self, review_id: &str, model: &str, input_hash: &str, content: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO review_walkthrough (review_id, recorded_at, model, input_hash, content)
             VALUES (?1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?2, ?3, ?4)
             ON CONFLICT(review_id) DO UPDATE SET recorded_at = excluded.recorded_at, model = excluded.model,
                 input_hash = excluded.input_hash, content = excluded.content",
            params![review_id, model, input_hash, redact(content)],
        )?;
        Ok(())
    }

    /// El recorrido guiado de una revisión, si se escribió.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn walkthrough(&self, review_id: &str) -> Result<Option<StoredWalkthrough>> {
        Ok(self
            .conn
            .query_row(
                "SELECT recorded_at, model, input_hash, content FROM review_walkthrough WHERE review_id = ?1",
                [review_id],
                |row| {
                    Ok(StoredWalkthrough {
                        recorded_at: row.get(0)?,
                        model: row.get(1)?,
                        input_hash: row.get(2)?,
                        content: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Guarda el recorrido guiado que contó el agente (en JSON, redactado).
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn add_declared_walkthrough(&self, content: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO declared_walkthrough (recorded_at, content) VALUES (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?1)",
            [redact(content)],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Los recorridos que contó el agente, del más reciente al más antiguo:
    /// `(id, cuándo, JSON)`.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn declared_walkthroughs(&self, limit: usize) -> Result<Vec<(i64, String, String)>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT id, recorded_at, content FROM declared_walkthrough ORDER BY id DESC LIMIT ?1")?;
        let rows = statement
            .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Guarda la respuesta a una pregunta de comprobación (`yes`: la sabía; `no`:
    /// no la sabía) y cuenta los términos que aparecían en ella. Si ya se había
    /// respondido, se corrige: los términos no se cuentan dos veces.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn record_check(
        &mut self,
        review_id: &str,
        question: &str,
        verdict: &str,
        terms: &[(String, String)],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let before: Option<String> = tx
            .query_row(
                "SELECT verdict FROM learning_check WHERE review_id = ?1 AND question = ?2",
                [review_id, question],
                |row| row.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT INTO learning_check (review_id, question, verdict, answered_at)
             VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
             ON CONFLICT(review_id, question) DO UPDATE SET verdict = excluded.verdict, answered_at = excluded.answered_at",
            params![review_id, question, verdict],
        )?;
        for (term, meaning) in terms {
            let key = term.trim().to_lowercase();
            if key.is_empty() {
                continue;
            }
            // Lo que contaba la respuesta anterior se descuenta antes de contar la nueva.
            let undo = match before.as_deref() {
                Some("yes") => "known = MAX(known - 1, 0)",
                Some("no") => "missed = MAX(missed - 1, 0)",
                _ => "known = known",
            };
            let count = if verdict == "yes" { "known = known + 1" } else { "missed = missed + 1" };
            tx.execute(
                "INSERT INTO learning_term (term, meaning, last_at) VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
                 ON CONFLICT(term) DO NOTHING",
                params![key, meaning],
            )?;
            tx.execute(&format!("UPDATE learning_term SET {undo} WHERE term = ?1"), [&key])?;
            tx.execute(
                &format!("UPDATE learning_term SET {count}, meaning = ?2, last_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') WHERE term = ?1"),
                params![key, meaning],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Las respuestas a las preguntas de una revisión: `(pregunta, veredicto)`.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn checks(&self, review_id: &str) -> Result<Vec<(String, String)>> {
        let mut statement =
            self.conn.prepare_cached("SELECT question, verdict FROM learning_check WHERE review_id = ?1")?;
        let rows = statement.query_map([review_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Lo que se sabe de cada término: `(término, significado, veces sabido, veces fallado)`.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn learned_terms(&self) -> Result<Vec<(String, String, u32, u32)>> {
        let mut statement =
            self.conn.prepare_cached("SELECT term, meaning, known, missed FROM learning_term ORDER BY last_at DESC")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// La última auditoría del guion de una revisión.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn audit(&self, review_id: &str) -> Result<Option<StoredAudit>> {
        Ok(self
            .conn
            .query_row(
                "SELECT recorded_at, model, input_hash, findings FROM review_audit WHERE review_id = ?1",
                [review_id],
                |row| {
                    Ok(StoredAudit {
                        recorded_at: row.get(0)?,
                        model: row.get(1)?,
                        input_hash: row.get(2)?,
                        findings: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Guarda un momento de una revisión: el commit de cada repositorio (en JSON).
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn add_revision(&self, review_id: &str, heads: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO review_revision (review_id, recorded_at, heads)
             VALUES (?1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?2)",
            params![review_id, heads],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Los momentos guardados de una revisión, del más antiguo al más reciente.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn revisions(&self, review_id: &str) -> Result<Vec<ReviewRevision>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT id, recorded_at, heads FROM review_revision WHERE review_id = ?1 ORDER BY id")?;
        let rows = statement.query_map([review_id], |row| {
            Ok(ReviewRevision { id: row.get(0)?, recorded_at: row.get(1)?, heads: row.get(2)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Guarda un guion declarado (redactado) con los repositorios y ramas que toca.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn add_declared_storyline(&mut self, storyline: &str, repos: &[(String, String)]) -> Result<i64> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO declared_storyline (recorded_at, storyline) VALUES (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?1)",
            [redact(storyline)],
        )?;
        let id = tx.last_insert_rowid();
        for (repo, branch) in repos {
            tx.execute(
                "INSERT OR IGNORE INTO declared_storyline_repo (storyline_id, repo, branch) VALUES (?1, ?2, ?3)",
                params![id, repo, branch],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    /// El guion declarado más reciente de un repositorio y rama.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn latest_declared_storyline(&self, repo: &str, branch: &str) -> Result<Option<DeclaredStoryline>> {
        Ok(self
            .conn
            .query_row(
                "SELECT s.id, s.recorded_at, s.storyline FROM declared_storyline s
                 JOIN declared_storyline_repo r ON r.storyline_id = s.id
                 WHERE r.repo = ?1 AND r.branch = ?2 ORDER BY s.recorded_at DESC, s.id DESC LIMIT 1",
                [repo, branch],
                |row| Ok(DeclaredStoryline { id: row.get(0)?, recorded_at: row.get(1)?, storyline: row.get(2)? }),
            )
            .optional()?)
    }

    /// Último punto de control de una sesión.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn checkpoint(&self, session_id: &str) -> Result<Option<StoredCheckpoint>> {
        Ok(self
            .conn
            .query_row(
                "SELECT must_total, must_pending FROM session_checkpoint WHERE session_id = ?1",
                [session_id],
                |row| {
                    let (total, pending): (i64, i64) = (row.get(0)?, row.get(1)?);
                    Ok(StoredCheckpoint {
                        must_total: usize::try_from(total).unwrap_or_default(),
                        must_pending: usize::try_from(pending).unwrap_or_default(),
                    })
                },
            )
            .optional()?)
    }

    /// Guarda (o sustituye) el punto de control de una sesión.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_checkpoint(&self, session_id: &str, checkpoint: StoredCheckpoint) -> Result<()> {
        let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        self.conn.execute(
            "INSERT INTO session_checkpoint (session_id, must_total, must_pending, checked_at)
             VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
             ON CONFLICT(session_id) DO UPDATE SET must_total = excluded.must_total,
                 must_pending = excluded.must_pending, checked_at = excluded.checked_at",
            params![session_id, count(checkpoint.must_total), count(checkpoint.must_pending)],
        )?;
        Ok(())
    }

    /// Lo que la persona dice que entiende de cada paso: su clave → (hash del
    /// contenido cuando lo dijo, `clear` o `doubt`).
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn understandings(&self, review_id: &str) -> Result<HashMap<String, (String, String)>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT step_key, content_hash, state FROM review_understanding WHERE review_id = ?1")?;
        let rows = statement.query_map([review_id], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Guarda lo que se entiende de un paso; `None` lo quita.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_understanding(
        &self,
        review_id: &str,
        step_key: &str,
        content_hash: &str,
        state: Option<&str>,
    ) -> Result<()> {
        match state {
            Some(state) => self.conn.execute(
                "INSERT INTO review_understanding (review_id, step_key, content_hash, state, updated_at)
                 VALUES (?1, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
                 ON CONFLICT(review_id, step_key) DO UPDATE SET content_hash = excluded.content_hash,
                     state = excluded.state, updated_at = excluded.updated_at",
                params![review_id, step_key, content_hash, state],
            )?,
            None => self.conn.execute(
                "DELETE FROM review_understanding WHERE review_id = ?1 AND step_key = ?2",
                params![review_id, step_key],
            )?,
        };
        Ok(())
    }

    /// Suma tiempo a un momento de una revisión.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn add_review_time(&self, review_id: &str, moment: &str, seconds: u32) -> Result<()> {
        self.conn.execute(
            "INSERT INTO review_time (review_id, moment, seconds) VALUES (?1, ?2, ?3)
             ON CONFLICT(review_id, moment) DO UPDATE SET seconds = seconds + excluded.seconds",
            params![review_id, moment, seconds],
        )?;
        Ok(())
    }

    /// Cuánto tiempo se ha pasado en cada momento de una revisión, en segundos.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn review_times(&self, review_id: &str) -> Result<BTreeMap<String, u64>> {
        let mut statement = self.conn.prepare_cached("SELECT moment, seconds FROM review_time WHERE review_id = ?1")?;
        let rows = statement.query_map([review_id], |row| {
            let seconds: i64 = row.get(1)?;
            Ok((row.get(0)?, u64::try_from(seconds).unwrap_or_default()))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Los pasos que dejaron dudas, en cualquier revisión: (revisión, clave del paso, cuándo).
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn doubt_steps(&self) -> Result<Vec<(String, String, String)>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT review_id, step_key, updated_at FROM review_understanding WHERE state = 'doubt' ORDER BY updated_at DESC",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// El tiempo de cada momento en todas las revisiones: momento → (segundos en total, revisiones).
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn all_review_times(&self) -> Result<BTreeMap<String, (u64, usize)>> {
        let mut statement =
            self.conn.prepare_cached("SELECT moment, SUM(seconds), COUNT(*) FROM review_time GROUP BY moment")?;
        let rows = statement.query_map([], |row| {
            let (seconds, reviews): (i64, i64) = (row.get(1)?, row.get(2)?);
            Ok((
                row.get(0)?,
                (u64::try_from(seconds).unwrap_or_default(), usize::try_from(reviews).unwrap_or_default()),
            ))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Lo que se conoce de otras revisiones: los pasos que se aprobaron o se
    /// dijo entender, como (revisión, clave del paso, cuándo). Con eso se sabe
    /// qué clases ya se han revisado antes y se pueden dar por conocidas.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn known_steps(&self, except_review: &str) -> Result<Vec<(String, String, String)>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT session_id, step_key, reviewed_at FROM review_mark WHERE session_id != ?1 AND verdict = 'ok'
             UNION
             SELECT review_id, step_key, updated_at FROM review_understanding WHERE review_id != ?1 AND state = 'clear'",
        )?;
        let rows = statement.query_map([except_review], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// La explicación de una revisión con las palabras de quien revisa: (texto,
    /// motivo si se la saltó, cuándo).
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn review_explanation(&self, review_id: &str) -> Result<Option<(String, Option<String>, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT text, skipped, created_at FROM review_explanation WHERE review_id = ?1",
                [review_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?)
    }

    /// Guarda (o sustituye) la explicación de una revisión, o el motivo para saltarla.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_review_explanation(&self, review_id: &str, text: &str, skipped: Option<&str>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO review_explanation (review_id, text, skipped, created_at)
             VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
             ON CONFLICT(review_id) DO UPDATE SET text = excluded.text, skipped = excluded.skipped,
                 created_at = excluded.created_at",
            params![review_id, text, skipped],
        )?;
        Ok(())
    }

    /// Lo que ya se le pidió registrar al agente en una sesión: cada cosa con
    /// la huella de cómo era cuando se pidió.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn record_requests(&self, session_id: &str) -> Result<HashMap<String, String>> {
        let mut statement =
            self.conn.prepare_cached("SELECT item, fingerprint FROM record_request WHERE session_id = ?1")?;
        let rows = statement.query_map([session_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Anota que se pidió registrar estas cosas, sustituyendo lo anterior de cada una.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_record_requests(&mut self, session_id: &str, items: &[(String, String)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut statement = tx.prepare_cached(
                "INSERT INTO record_request (session_id, item, fingerprint, requested_at)
                 VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
                 ON CONFLICT(session_id, item) DO UPDATE SET fingerprint = excluded.fingerprint,
                     requested_at = excluded.requested_at",
            )?;
            for (item, fingerprint) in items {
                statement.execute(params![session_id, item, fingerprint])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Coberturas guardadas de una sesión, por turno.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn coverages(&self, session_id: &str) -> Result<HashMap<usize, StoredCoverage>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT turn, input_hash, model, coverage FROM review_coverage WHERE session_id = ?1")?;
        let rows = statement.query_map([session_id], |row| {
            let turn: i64 = row.get(0)?;
            Ok((
                usize::try_from(turn).unwrap_or_default(),
                StoredCoverage { input_hash: row.get(1)?, model: row.get(2)?, coverage: row.get(3)? },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Guarda (o sustituye) la cobertura de un turno.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn save_coverage(&self, session_id: &str, turn: usize, stored: &StoredCoverage) -> Result<()> {
        self.conn.execute(
            "INSERT INTO review_coverage (session_id, turn, input_hash, model, coverage, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
             ON CONFLICT(session_id, turn) DO UPDATE SET input_hash = excluded.input_hash, model = excluded.model,
                 coverage = excluded.coverage, created_at = excluded.created_at",
            params![
                session_id,
                i64::try_from(turn).unwrap_or(i64::MAX),
                stored.input_hash,
                stored.model,
                stored.coverage
            ],
        )?;
        Ok(())
    }

    /// Sesiones con ediciones, de la más reciente a la más antigua.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn sessions(&self, limit: usize) -> Result<Vec<SessionSummary>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT s.id, s.first_at, s.last_at, COUNT(e.id), COUNT(DISTINCT e.path), s.agent
             FROM session s JOIN edit e ON e.session_id = s.id
             GROUP BY s.id ORDER BY s.last_at DESC LIMIT ?1",
        )?;
        let rows = statement.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
            let count = |index| row.get::<_, i64>(index).map(|n| usize::try_from(n).unwrap_or_default());
            Ok(SessionSummary {
                id: row.get(0)?,
                first_at: row.get(1)?,
                last_at: row.get(2)?,
                edits: count(3)?,
                files: count(4)?,
                agent: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Ficheros (rutas normalizadas) que editó una sesión.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn session_paths(&self, session_id: &str) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare_cached("SELECT DISTINCT path FROM edit WHERE session_id = ?1")?;
        let rows = statement.query_map([session_id], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Reasigna el proyecto de las decisiones de una sesión sin volver a extraerlas.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_decisions_project(&self, session_id: &str, project: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE decision SET project = ?2 WHERE session_id = ?1 AND project IS NOT ?2",
            params![session_id, project],
        )?;
        Ok(())
    }

    /// Mensajes de diálogo que tenía una sesión cuando se extrajeron sus
    /// decisiones; `None` si nunca se extrajeron.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn extracted_turns(&self, session_id: &str) -> Result<Option<usize>> {
        let turns: Option<i64> = self
            .conn
            .query_row("SELECT turns FROM decision_extraction WHERE session_id = ?1", [session_id], |row| row.get(0))
            .optional()?;
        Ok(turns.map(|n| usize::try_from(n).unwrap_or_default()))
    }

    /// Sustituye las decisiones de una sesión por las de una extracción nueva y
    /// marca como reemplazadas las que una decisión posterior dice reemplazar.
    ///
    /// # Errors
    /// Si falla alguna escritura; en ese caso no cambia nada.
    pub fn replace_decisions(&mut self, batch: &SessionDecisions) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM decision WHERE session_id = ?1", [batch.session_id])?;
        tx.execute("DELETE FROM decision_supersession WHERE new_session_id = ?1", [batch.session_id])?;
        for decision in batch.decisions {
            tx.execute(
                "INSERT INTO decision (session_id, project, title, decision, rationale, alternatives, status,
                                       decided_at, extractor, uid, scope, scope_path)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    batch.session_id,
                    batch.project,
                    decision.title,
                    decision.decision,
                    decision.rationale,
                    serde_json::to_string(&decision.alternatives).unwrap_or_else(|_| "[]".to_owned()),
                    decision.status,
                    batch.decided_at,
                    batch.extractor,
                    decision_uid(batch.session_id, &decision.title),
                    decision.scope,
                    decision.scope_path
                ],
            )?;
            // Solo una decisión tomada reemplaza a otra; una propuesta, no.
            if decision.status == "accepted" {
                for old_uid in &decision.replaces {
                    tx.execute(
                        "INSERT OR IGNORE INTO decision_supersession (old_uid, new_session_id, new_title)
                         VALUES (?1, ?2, ?3)",
                        params![old_uid, batch.session_id, decision.title],
                    )?;
                }
            }
            let id = tx.last_insert_rowid();
            for entity in &decision.entities {
                tx.execute(
                    "INSERT OR IGNORE INTO decision_entity (decision_id, entity) VALUES (?1, ?2)",
                    params![id, entity],
                )?;
            }
        }
        for decision in batch.decisions.iter().filter(|d| !d.supersedes.is_empty()) {
            tx.execute(
                "UPDATE decision SET status = 'superseded', superseded_by = ?1
                 WHERE session_id = ?2 AND title = ?3 COLLATE NOCASE AND title <> ?1",
                params![decision.title, batch.session_id, decision.supersedes],
            )?;
        }
        tx.execute(
            "INSERT INTO decision_extraction (session_id, turns, extractor) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id) DO UPDATE SET turns = excluded.turns, extractor = excluded.extractor",
            params![batch.session_id, i64::try_from(batch.turns).unwrap_or(i64::MAX), batch.extractor],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Busca en las peticiones, explicaciones, rutas y símbolos de las
    /// ediciones y en las decisiones. Las ediciones de una misma petición se
    /// agrupan; los dos tipos se mezclan por su puesto en su propia lista.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn search(&self, query: &SearchQuery) -> Result<Vec<SearchHit>> {
        self.search_with(query, None)
    }

    /// Como [`Store::search`], mezclando además lo más parecido en
    /// significado al vector de la consulta (encuentra sinónimos y frases
    /// distintas que dicen lo mismo).
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn search_with(&self, query: &SearchQuery, semantic: Option<SemanticQuery>) -> Result<Vec<SearchHit>> {
        let project_prefix = query.project.as_ref().map(|project| format!("{}/", project.trim_end_matches('/')));
        let mut lists: Vec<Vec<String>> = Vec::new();
        let mut by_key: HashMap<String, SearchHit> = HashMap::new();
        let mut by_meaning: std::collections::HashSet<String> = std::collections::HashSet::new();
        if let Some(fts) = fts_query(&query.text) {
            let requests = self.search_requests(&fts, project_prefix.as_deref())?;
            let decisions = self.search_decisions(&fts, query)?;
            lists.push(requests.iter().map(|(key, _)| key.clone()).collect());
            lists.push(decisions.iter().map(|(key, _)| key.clone()).collect());
            by_key.extend(requests.into_iter().chain(decisions));
        }
        if let Some(semantic) = semantic {
            let nearest = self.nearest(semantic, SEMANTIC_CANDIDATES)?;
            by_meaning.extend(nearest.iter().cloned());
            lists.push(nearest);
        }
        let mut hits = Vec::new();
        for (key, score) in fuse_ranks(&lists) {
            if hits.len() >= query.limit.max(1) {
                break;
            }
            let (hit, by_words) = match by_key.remove(&key) {
                Some(hit) => (Some(hit), true),
                None => (self.hit_for_key(&key, query, project_prefix.as_deref())?, false),
            };
            let found = match (by_words, by_meaning.contains(&key)) {
                (true, true) => FoundBy::Both,
                (false, _) => FoundBy::Meaning,
                (true, false) => FoundBy::Words,
            };
            if let Some(mut hit) = hit {
                match &mut hit {
                    SearchHit::Request { score: s, found_by, .. } | SearchHit::Decision { score: s, found_by, .. } => {
                        *s = score;
                        *found_by = found;
                    }
                }
                hits.push(hit);
            }
        }
        Ok(hits)
    }

    /// Claves de los textos más parecidos al vector, del más al menos.
    fn nearest(&self, semantic: SemanticQuery, limit: usize) -> Result<Vec<String>> {
        let query = normalized(semantic.vector);
        let mut statement = self.conn.prepare_cached("SELECT key, vector FROM embedding WHERE model = ?1")?;
        let rows =
            statement.query_map([semantic.model], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)))?;
        let mut scored = Vec::new();
        for row in rows {
            let (key, bytes) = row?;
            let vector = vector_from_bytes(&bytes);
            if vector.len() == query.len() {
                let similarity: f32 = vector.iter().zip(&query).map(|(a, b)| a * b).sum();
                scored.push((key, similarity));
            }
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        Ok(scored.into_iter().take(limit).map(|(key, _)| key).collect())
    }

    /// Resultado de una clave que solo encontró la búsqueda por significado,
    /// si cumple los filtros de la consulta.
    fn hit_for_key(&self, key: &str, query: &SearchQuery, project_prefix: Option<&str>) -> Result<Option<SearchHit>> {
        let mut parts = key.split('\u{1f}');
        match (parts.next(), parts.next(), parts.next()) {
            (Some("request"), Some(session_id), Some(group)) => {
                let mut statement = self.conn.prepare_cached(
                    "SELECT e.session_id, e.at, e.prompt, e.path, substr(COALESCE(e.rationale, e.prompt, ''), 1, 160),
                            (SELECT group_concat(s.qualified_name, char(31)) FROM edit_symbol s
                             WHERE s.edit_id = e.id AND s.role = 'touched')
                     FROM edit e
                     WHERE e.session_id = ?1 AND COALESCE(e.prompt, e.path) = ?2
                       AND (?3 IS NULL OR e.path LIKE ?3 || '%')
                     ORDER BY e.at",
                )?;
                let rows = statement.query_map(params![session_id, group, project_prefix], request_row)?;
                Ok(group_requests(rows)?.into_iter().next().map(|(_, hit)| hit))
            }
            (Some("decision"), Some(uid), None) => {
                let Some(decision) = self.decisions_by_uid(uid)?.into_iter().find(|d| d.uid == uid) else {
                    return Ok(None);
                };
                let in_project =
                    query.project.is_none() || decision.project == query.project || decision.scope == "user";
                let active = query.include_inactive || decision.status == "accepted";
                Ok((in_project && active).then(|| {
                    let snippet = decision.decision.chars().take(160).collect();
                    SearchHit::Decision { decision: Box::new(decision), snippet, score: 0.0, found_by: FoundBy::Words }
                }))
            }
            _ => Ok(None),
        }
    }

    /// Textos (peticiones y decisiones) sin vector con `model`, o cuyo texto
    /// cambió desde que se calculó, como mucho `limit`.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn pending_embeddings(&self, model: &str, limit: usize) -> Result<Vec<PendingEmbedding>> {
        let mut known: HashMap<String, String> = HashMap::new();
        {
            let mut statement = self.conn.prepare_cached("SELECT key, text_hash FROM embedding WHERE model = ?1")?;
            for row in statement.query_map([model], |row| Ok((row.get(0)?, row.get(1)?)))? {
                let (key, hash) = row?;
                known.insert(key, hash);
            }
        }
        let mut texts: Vec<(String, String)> = Vec::new();
        {
            let mut statement = self.conn.prepare_cached(
                "SELECT e.session_id, COALESCE(e.prompt, e.path), MIN(e.prompt), MIN(e.rationale), group_concat(DISTINCT e.path)
                 FROM edit e GROUP BY e.session_id, COALESCE(e.prompt, e.path) ORDER BY MAX(e.at) DESC",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })?;
            for row in rows {
                let (session_id, group, prompt, rationale, paths) = row?;
                let files: Vec<&str> = paths
                    .as_deref()
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|path| path.rsplit('/').next())
                    .filter(|name| !name.is_empty())
                    .take(EMBED_FILES)
                    .collect();
                let text = [
                    prompt.map(|p| clip_chars(&p, EMBED_PROMPT_CHARS)),
                    rationale.map(|r| clip_chars(&r, EMBED_RATIONALE_CHARS)),
                    Some(files.join(" ")),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n");
                texts.push((format!("request\u{1f}{session_id}\u{1f}{group}"), clip_chars(&text, EMBED_MAX_CHARS)));
            }
        }
        {
            let mut statement = self.conn.prepare_cached("SELECT uid, title, decision, rationale FROM decision")?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (uid, title, decision, rationale) = row?;
                let text = format!("{title}\n{decision}\n{rationale}");
                texts.push((format!("decision\u{1f}{uid}"), clip_chars(&text, EMBED_MAX_CHARS)));
            }
        }
        Ok(texts
            .into_iter()
            .filter_map(|(key, text)| {
                let text_hash = blake3::hash(text.as_bytes()).to_hex()[..16].to_owned();
                (known.get(&key) != Some(&text_hash)).then_some(PendingEmbedding { key, text, text_hash })
            })
            .take(limit)
            .collect())
    }

    /// Guarda vectores calculados con `model` (normalizados, para comparar con
    /// un producto escalar).
    ///
    /// # Errors
    /// Si falla la escritura; no se guarda ninguno.
    pub fn save_embeddings(&mut self, model: &str, items: &[(&PendingEmbedding, Vec<f32>)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO embedding (key, model, text_hash, vector) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(key, model) DO UPDATE SET text_hash = excluded.text_hash, vector = excluded.vector",
            )?;
            for (pending, vector) in items {
                let bytes: Vec<u8> = normalized(vector).iter().flat_map(|v| v.to_le_bytes()).collect();
                insert.execute(params![pending.key, model, pending.text_hash, bytes])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Cuántos textos tienen vector con `model`.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn embedded(&self, model: &str) -> Result<usize> {
        let count: i64 =
            self.conn.query_row("SELECT COUNT(*) FROM embedding WHERE model = ?1", [model], |row| row.get(0))?;
        Ok(usize::try_from(count).unwrap_or_default())
    }

    fn search_requests(&self, fts: &str, project_prefix: Option<&str>) -> Result<Vec<(String, SearchHit)>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT e.session_id, e.at, e.prompt, e.path, snippet(edit_fts, 0, '[', ']', '…', 12),
                    (SELECT group_concat(s.qualified_name, char(31)) FROM edit_symbol s
                     WHERE s.edit_id = e.id AND s.role = 'touched')
             FROM edit_fts JOIN edit e ON e.rowid = edit_fts.rowid
             WHERE edit_fts MATCH ?1 AND (?2 IS NULL OR e.path LIKE ?2 || '%')
             ORDER BY bm25(edit_fts) LIMIT 400",
        )?;
        let rows = statement.query_map(params![fts, project_prefix], request_row)?;
        group_requests(rows)
    }

    fn search_decisions(&self, fts: &str, query: &SearchQuery) -> Result<Vec<(String, SearchHit)>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT d.id, snippet(decision_fts, -1, '[', ']', '…', 12)
             FROM decision_fts JOIN decision_view d ON d.id = decision_fts.rowid
             WHERE decision_fts MATCH ?1 AND (?2 IS NULL OR d.project = ?2 OR d.scope = 'user')
               AND (?3 OR d.effective_status = 'accepted')
             ORDER BY bm25(decision_fts) LIMIT 100",
        )?;
        let ids: Vec<(i64, String)> = statement
            .query_map(params![fts, query.project, query.include_inactive], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut hits = Vec::new();
        for (id, snippet) in ids {
            if let Some(decision) = self.decision(id)? {
                hits.push((
                    format!("decision\u{1f}{}", decision.uid),
                    SearchHit::Decision { decision: Box::new(decision), snippet, score: 0.0, found_by: FoundBy::Words },
                ));
            }
        }
        Ok(hits)
    }

    /// Proyectos con alguna decisión.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn decision_projects(&self) -> Result<Vec<String>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT DISTINCT project FROM decision WHERE project IS NOT NULL ORDER BY project")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Una decisión por su id.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn decision(&self, id: i64) -> Result<Option<StoredDecision>> {
        let filter = DecisionFilter { include_inactive: true, ..DecisionFilter::default() };
        Ok(self.decisions_where(&filter, Some(id), None)?.into_iter().next())
    }

    /// Decisiones de la más reciente a la más antigua. Por defecto solo las
    /// vigentes (aceptadas), que son las que conviene recordar.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn decisions(&self, filter: &DecisionFilter) -> Result<Vec<StoredDecision>> {
        self.decisions_where(filter, None, None)
    }

    /// Decisiones (también inactivas) cuyo id estable empieza por `prefix`.
    ///
    /// # Errors
    /// Si falla la consulta.
    pub fn decisions_by_uid(&self, prefix: &str) -> Result<Vec<StoredDecision>> {
        let filter = DecisionFilter { include_inactive: true, ..DecisionFilter::default() };
        self.decisions_where(&filter, None, Some(prefix))
    }

    /// Fija a mano el estado de una decisión (`None` lo devuelve al extraído).
    /// Sobrevive a volver a extraer su sesión.
    ///
    /// # Errors
    /// Si falla la escritura.
    pub fn set_decision_status(&self, uid: &str, status: Option<&str>) -> Result<()> {
        match status {
            Some(status) => self.conn.execute(
                "INSERT INTO decision_override (uid, status, at) VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
                 ON CONFLICT(uid) DO UPDATE SET status = excluded.status, at = excluded.at",
                params![uid, status],
            )?,
            None => self.conn.execute("DELETE FROM decision_override WHERE uid = ?1", [uid])?,
        };
        Ok(())
    }

    fn decisions_where(
        &self,
        filter: &DecisionFilter,
        id: Option<i64>,
        uid: Option<&str>,
    ) -> Result<Vec<StoredDecision>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT d.id, d.session_id, d.project, d.title, d.decision, d.rationale, d.alternatives,
                    d.effective_status, d.effective_superseded_by, d.decided_at, d.extractor,
                    (SELECT group_concat(entity, char(31)) FROM decision_entity WHERE decision_id = d.id),
                    d.uid, d.scope, d.scope_path, d.overridden
             FROM decision_view d
             WHERE (?1 IS NULL OR EXISTS (SELECT 1 FROM decision_entity e WHERE e.decision_id = d.id AND e.entity = ?1))
               AND (?2 IS NULL OR d.project = ?2 OR d.scope = 'user')
               AND (?3 OR d.effective_status = 'accepted')
               AND (?4 IS NULL OR d.id = ?4)
               AND (?5 IS NULL OR d.scope = ?5)
               AND (?6 IS NULL OR d.uid LIKE ?6 || '%')
             ORDER BY d.decided_at DESC, d.id",
        )?;
        let entity = filter.entity.as_ref().map(|entity| entity.trim().to_lowercase());
        let rows = statement.query_map(
            params![entity, filter.project, filter.include_inactive, id, filter.scope, uid],
            |row| {
                let alternatives: String = row.get(6)?;
                let entities: Option<String> = row.get(11)?;
                let mut entities: Vec<String> =
                    entities.map(|list| list.split('\u{1f}').map(str::to_owned).collect()).unwrap_or_default();
                entities.sort();
                Ok(StoredDecision {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    project: row.get(2)?,
                    title: row.get(3)?,
                    decision: row.get(4)?,
                    rationale: row.get(5)?,
                    alternatives: serde_json::from_str(&alternatives).unwrap_or_default(),
                    entities,
                    status: row.get(7)?,
                    superseded_by: row.get(8)?,
                    decided_at: row.get(9)?,
                    extractor: row.get(10)?,
                    uid: row.get::<_, Option<String>>(12)?.unwrap_or_default(),
                    scope: row.get(13)?,
                    scope_path: row.get(14)?,
                    overridden: row.get(15)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// # Errors
    /// Si falla la consulta.
    pub fn stats(&self) -> Result<StoreStats> {
        let count = |sql: &str| -> Result<usize> {
            let n: i64 = self.conn.query_row(sql, [], |row| row.get(0))?;
            Ok(usize::try_from(n).unwrap_or_default())
        };
        Ok(StoreStats {
            transcripts: count("SELECT COUNT(*) FROM transcript")?,
            sessions: count("SELECT COUNT(*) FROM session")?,
            edits: count("SELECT COUNT(*) FROM edit")?,
            anchored_symbols: count("SELECT COUNT(DISTINCT qualified_name) FROM edit_symbol")?,
        })
    }
}

fn insert_edit(tx: &Transaction, indexed: &IndexedEdit) -> Result<()> {
    let edit = indexed.edit;
    let origin = &edit.origin;
    tx.execute(
        "INSERT INTO session (id, agent, cwd, first_at, last_at) VALUES (?1, ?2, ?3, ?4, ?4)
         ON CONFLICT(id) DO UPDATE SET
             first_at = MIN(COALESCE(first_at, excluded.first_at), excluded.first_at),
             last_at = MAX(COALESCE(last_at, excluded.last_at), excluded.last_at)",
        params![
            origin.session_id,
            origin.agent,
            origin.cwd.as_ref().map(|cwd| cwd.display().to_string()),
            origin.timestamp
        ],
    )?;

    let (status, anchor, reason) = match indexed.outcome {
        AnchorOutcome::Anchored(anchor) => ("anchored", Some(anchor), None),
        AnchorOutcome::FileOnly => ("file_only", None, None),
        AnchorOutcome::NoChange => ("no_change", None, None),
        AnchorOutcome::Unresolved { reason } => ("unresolved", None, Some(reason.as_str())),
    };
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO edit (id, session_id, at, path, kind, status, confidence, module_level,
                                     unresolved_reason, prompt, rationale, changed_lines)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            origin.event_id,
            origin.session_id,
            origin.timestamp,
            indexed.path,
            kind_name(edit.kind),
            status,
            anchor.map(|a| confidence_name(a.confidence)),
            anchor.is_some_and(|a| a.module_level),
            reason,
            edit.context.prompt,
            edit.context.rationale,
            serde_json::to_string(indexed.changed_lines).unwrap_or_else(|_| "[]".to_owned()),
        ],
    )?;
    if inserted == 1 {
        let symbols: Vec<&str> = anchor
            .map(|a| a.symbols.iter().chain(&a.removed).map(|s| s.qualified_name.as_str()).collect())
            .unwrap_or_default();
        let (body, symbols) =
            search_body(indexed.path, edit.context.prompt.as_deref(), edit.context.rationale.as_deref(), &symbols);
        tx.execute(
            "INSERT INTO edit_fts (rowid, body, symbols) VALUES (last_insert_rowid(), ?1, ?2)",
            [body, symbols],
        )?;
    }
    let Some(anchor) = anchor else { return Ok(()) };
    let roles = anchor.symbols.iter().map(|s| ("touched", s)).chain(anchor.removed.iter().map(|s| ("removed", s)));
    // Edición ya indexada antes: solo se completa la huella si le falta, sin
    // añadir símbolos que el anclaje actual nombre de otra forma.
    if inserted == 0 {
        let mut backfill = tx.prepare_cached(
            "UPDATE edit_symbol SET shape_hash = ?4, sketch = ?5, tokens = ?6
             WHERE edit_id = ?1 AND role = ?2 AND qualified_name = ?3 AND shape_hash IS NULL",
        )?;
        for (role, symbol) in roles {
            let fingerprint = &symbol.fingerprint;
            backfill.execute(params![
                origin.event_id,
                role,
                symbol.qualified_name,
                fingerprint.shape_hash,
                fingerprint.sketch_bytes(),
                i64::try_from(fingerprint.tokens).unwrap_or(i64::MAX)
            ])?;
        }
        return Ok(());
    }
    let mut insert_symbol = tx.prepare_cached(
        "INSERT OR IGNORE INTO edit_symbol (edit_id, role, qualified_name, kind, start_line, end_line, body_hash,
                                            shape_hash, sketch, tokens, own_name)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )?;
    for (role, symbol) in roles {
        let fingerprint = &symbol.fingerprint;
        insert_symbol.execute(params![
            origin.event_id,
            role,
            symbol.qualified_name,
            symbol_kind_name(symbol.kind),
            i64::try_from(symbol.start_line).unwrap_or(i64::MAX),
            i64::try_from(symbol.end_line).unwrap_or(i64::MAX),
            symbol.body_hash,
            fingerprint.shape_hash,
            fingerprint.sketch_bytes(),
            i64::try_from(fingerprint.tokens).unwrap_or(i64::MAX),
            own_name(&symbol.qualified_name)
        ])?;
    }
    Ok(())
}

/// Redacta las columnas de texto de una tabla; las filas que cambian se
/// borran de `fts` (si se da) para volver a indexarlas limpias.
fn redact_columns(tx: &Transaction, table: &str, key: &str, columns: &[&str], fts: Option<&str>) -> Result<()> {
    let select = format!("SELECT {key}, {} FROM {table}", columns.join(", "));
    let rows: Vec<(i64, Vec<Option<String>>)> = {
        let mut statement = tx.prepare(&select)?;
        let mapped = statement.query_map([], |row| {
            let values = (1..=columns.len())
                .map(|index| row.get::<_, Option<String>>(index))
                .collect::<rusqlite::Result<_>>()?;
            Ok((row.get(0)?, values))
        })?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    for (id, values) in rows {
        for (column, value) in columns.iter().zip(values) {
            let Some(value) = value else { continue };
            if let std::borrow::Cow::Owned(clean) = redact(&value) {
                tx.execute(&format!("UPDATE {table} SET {column} = ?1 WHERE {key} = ?2"), params![clean, id])?;
                if let Some(fts) = fts {
                    tx.execute(&format!("DELETE FROM {fts} WHERE rowid = ?1"), [id])?;
                }
            }
        }
    }
    Ok(())
}

/// Edición aún sin indexar: rowid, ruta, petición, explicación y símbolos.
type PendingSearchRow = (i64, String, Option<String>, Option<String>, Option<String>);

/// Texto por el que se encuentra una edición: la prosa (petición,
/// explicación y ruta), de la que salen los fragmentos, y los símbolos,
/// también partidos en palabras (`hashPassword` → `hash Password`) para que
/// «password» los encuentre.
fn search_body(path: &str, prompt: Option<&str>, rationale: Option<&str>, symbols: &[&str]) -> (String, String) {
    let body = [prompt, rationale, Some(path)].into_iter().flatten().collect::<Vec<_>>().join("\n");
    let symbols = symbols
        .iter()
        .filter(|s| !s.is_empty())
        .map(|symbol| format!("{symbol} {}", split_identifier(symbol)))
        .collect::<Vec<_>>()
        .join("\n");
    (body, symbols)
}

/// `UserService.hashPassword` → `User Service hash Password`.
fn split_identifier(identifier: &str) -> String {
    let mut words = String::new();
    let mut previous: Option<char> = None;
    for c in identifier.chars() {
        let boundary = previous.is_some_and(|p| (p.is_lowercase() || p.is_ascii_digit()) && c.is_uppercase());
        if boundary || (!c.is_alphanumeric() && !words.ends_with(' ')) {
            words.push(' ');
        }
        if c.is_alphanumeric() {
            words.push(c);
        }
        previous = Some(c);
    }
    words.trim().to_owned()
}

/// Consulta FTS5 con las palabras de la persona: todas deben aparecer, la
/// última también como prefijo (se busca mientras se escribe).
fn fts_query(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let (last, rest) = words.split_last()?;
    let mut query: Vec<String> = rest.iter().map(|word| format!("\"{word}\"")).collect();
    query.push(format!("\"{last}\"*"));
    Some(query.join(" "))
}

/// Une listas ordenadas por relevancia sumando 1/(k + puesto) de cada una
/// (reciprocal rank fusion): no hace falta que sus puntuaciones sean comparables.
fn fuse_ranks(lists: &[Vec<String>]) -> Vec<(String, f64)> {
    const K: f64 = 60.0;
    let mut scores: HashMap<String, f64> = HashMap::new();
    for list in lists {
        for (rank, key) in (1u32..).zip(list) {
            *scores.entry(key.clone()).or_default() += 1.0 / (K + f64::from(rank));
        }
    }
    let mut fused: Vec<(String, f64)> = scores.into_iter().collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    fused
}

/// Una fila de edición para agrupar en peticiones.
type RequestRow = (String, Option<String>, Option<String>, String, String, Option<String>);

fn request_row(row: &rusqlite::Row) -> rusqlite::Result<RequestRow> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))
}

/// Agrupa las ediciones por petición conservando el orden de la primera de
/// cada una.
fn group_requests(rows: impl Iterator<Item = rusqlite::Result<RequestRow>>) -> Result<Vec<(String, SearchHit)>> {
    let mut order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, SearchHit> = HashMap::new();
    for row in rows {
        let (session_id, at, prompt, path, snippet, symbols) = row?;
        let key = format!("request\u{1f}{session_id}\u{1f}{}", prompt.as_deref().unwrap_or(&path));
        let hit = grouped.entry(key.clone()).or_insert_with(|| {
            order.push(key.clone());
            SearchHit::Request {
                session_id,
                at: at.clone(),
                prompt,
                snippet,
                paths: Vec::new(),
                symbols: Vec::new(),
                edits: 0,
                score: 0.0,
                found_by: FoundBy::Words,
            }
        });
        if let SearchHit::Request { at: latest, paths, symbols: all, edits, .. } = hit {
            *edits += 1;
            if at > *latest {
                latest.clone_from(&at);
            }
            for symbol in symbols.as_deref().unwrap_or_default().split('\u{1f}').filter(|s| !s.is_empty()) {
                if !all.iter().any(|known| known.name == symbol && known.path == path) {
                    all.push(HitSymbol { path: path.clone(), name: symbol.to_owned() });
                }
            }
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    Ok(order.into_iter().filter_map(|key| grouped.remove(&key).map(|hit| (key, hit))).collect())
}

/// Candidatos de la búsqueda por significado antes de mezclar.
const SEMANTIC_CANDIDATES: usize = 50;
// Lo que entra en el texto de un vector. Las peticiones pueden traer
// documentos pegados enteros: el principio basta para su significado y así
// cabe en el contexto de los modelos de embeddings (nomic-embed-text en
// Ollama usa 2048 tokens por defecto; unos 2000 caracteres quedan holgados).
const EMBED_PROMPT_CHARS: usize = 900;
const EMBED_RATIONALE_CHARS: usize = 700;
const EMBED_FILES: usize = 12;
const EMBED_MAX_CHARS: usize = 2000;

/// Los primeros `max` caracteres (no bytes) de `text`.
fn clip_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => text[..cut].to_owned(),
        None => text.to_owned(),
    }
}

fn normalized(vector: &[f32]) -> Vec<f32> {
    let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm == 0.0 { vector.to_vec() } else { vector.iter().map(|v| v / norm).collect() }
}

fn vector_from_bytes(bytes: &[u8]) -> Vec<f32> {
    bytes.as_chunks::<4>().0.iter().map(|chunk| f32::from_le_bytes(*chunk)).collect()
}

/// Id estable de una decisión: su sesión y su título sin mayúsculas.
#[must_use]
pub fn decision_uid(session_id: &str, title: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(session_id.as_bytes());
    hasher.update(&[0x1f]);
    hasher.update(title.trim().to_lowercase().as_bytes());
    hasher.finalize().to_hex()[..12].to_owned()
}

/// Último tramo del nombre cualificado: `UserService.register` → `register`.
fn own_name(qualified_name: &str) -> &str {
    qualified_name.rsplit(['.', ':']).next().unwrap_or(qualified_name)
}

/// Última aparición de cada símbolo entre las filas de `edit_symbol` que
/// cumplen `filter` (sobre `s` y `e`), con `params`.
fn latest_anchors(conn: &Connection, filter: &str, params: &[&dyn rusqlite::ToSql]) -> Result<Vec<AnchorState>> {
    let sql = format!(
        "SELECT e.path, s.qualified_name, s.role, e.id, e.at, s.shape_hash, s.sketch, s.tokens
         FROM edit_symbol s JOIN edit e ON e.id = s.edit_id
         WHERE {filter}
         ORDER BY e.at DESC, e.id DESC"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    let rows = statement.query_map(params, |row| {
        Ok(AnchorState {
            path: row.get(0)?,
            qualified_name: row.get(1)?,
            role: role_from(&row.get::<_, String>(2)?),
            edit_id: row.get(3)?,
            at: row.get(4)?,
            fingerprint: fingerprint_from(row.get(5)?, row.get::<_, Option<Vec<u8>>>(6)?.as_deref(), row.get(7)?),
        })
    })?;
    let mut seen = std::collections::HashSet::new();
    let mut latest = Vec::new();
    for state in rows {
        let state = state?;
        if seen.insert((state.path.clone(), state.qualified_name.clone())) {
            latest.push(state);
        }
    }
    Ok(latest)
}

fn role_from(role: &str) -> SymbolRole {
    if role == "removed" { SymbolRole::Removed } else { SymbolRole::Touched }
}

fn fingerprint_from(shape_hash: Option<String>, sketch: Option<&[u8]>, tokens: Option<i64>) -> Fingerprint {
    Fingerprint {
        shape_hash: shape_hash.unwrap_or_default(),
        sketch: sketch.map(Fingerprint::sketch_from_bytes).unwrap_or_default(),
        tokens: tokens.and_then(|n| usize::try_from(n).ok()).unwrap_or_default(),
    }
}

fn kind_name(kind: EditKind) -> &'static str {
    match kind {
        EditKind::Create => "create",
        EditKind::Rewrite => "rewrite",
        EditKind::Replace => "replace",
    }
}

fn confidence_name(confidence: Confidence) -> &'static str {
    match confidence {
        Confidence::Exact => "exact",
        Confidence::Approximate => "approximate",
    }
}

fn symbol_kind_name(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Function => "function",
        SymbolKind::Method => "method",
        SymbolKind::Class => "class",
        SymbolKind::Interface => "interface",
        SymbolKind::TypeAlias => "type_alias",
        SymbolKind::Enum => "enum",
        SymbolKind::Struct => "struct",
        SymbolKind::Trait => "trait",
        SymbolKind::Impl => "impl",
        SymbolKind::Module => "module",
        SymbolKind::Variable => "variable",
        SymbolKind::Test => "test",
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use huella_core::{AfterState, Anchor, EditOrigin, Symbol};

    use super::*;

    fn symbol(name: &str, hash: &str) -> Symbol {
        Symbol {
            qualified_name: name.into(),
            kind: SymbolKind::Method,
            start_line: 1,
            end_line: 3,
            body_hash: hash.into(),
            fingerprint: huella_core::Fingerprint::default(),
            byte_range: 0..10,
            depth: 1,
        }
    }

    fn edit(id: &str, session: &str, at: &str, prompt: &str) -> FileEdit {
        FileEdit {
            origin: EditOrigin {
                agent: "claude-code",
                session_id: session.into(),
                event_id: id.into(),
                timestamp: Some(at.into()),
                cwd: Some(PathBuf::from("/repo")),
            },
            path: PathBuf::from("/repo/src/user.ts"),
            kind: EditKind::Replace,
            before: None,
            after: AfterState::Known(String::new()),
            user_modified: false,
            context: EditContext { prompt: Some(prompt.into()), rationale: Some(format!("porque {prompt}")) },
        }
    }

    fn anchored(touched: &[(&str, &str)], removed: &[(&str, &str)]) -> AnchorOutcome {
        AnchorOutcome::Anchored(Anchor {
            symbols: touched.iter().map(|(name, hash)| symbol(name, hash)).collect(),
            removed: removed.iter().map(|(name, hash)| symbol(name, hash)).collect(),
            module_level: false,
            confidence: Confidence::Exact,
        })
    }

    fn save(store: &mut Store, offset: u64, items: &[(&FileEdit, &AnchorOutcome)]) {
        let indexed: Vec<IndexedEdit> = items
            .iter()
            .map(|(edit, outcome)| IndexedEdit { edit, path: "/repo/src/user.ts", outcome, changed_lines: &[(2, 2)] })
            .collect();
        let cursor = TranscriptCursor { offset, context: EditContext::default() };
        store.save("/t/s1.jsonl", &cursor, &indexed).unwrap();
    }

    #[test]
    fn history_lists_edits_of_a_symbol_newest_first_with_context() {
        let mut store = Store::open_in_memory().unwrap();
        let first = edit("e1", "s1", "2026-10-01T10:00:00Z", "valida el email");
        let second = edit("e2", "s2", "2026-10-02T10:00:00Z", "normaliza el email");
        let other = edit("e3", "s2", "2026-10-03T10:00:00Z", "otra cosa");
        let (a, b, c) = (
            anchored(&[("UserService.register", "h1")], &[]),
            anchored(&[("UserService.register", "h2")], &[]),
            anchored(&[("UserService.remove", "h9")], &[]),
        );
        save(&mut store, 100, &[(&first, &a), (&second, &b), (&other, &c)]);

        let history = store.history("/repo/src/user.ts", "UserService.register").unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].edit_id, "e2");
        assert_eq!(history[0].body_hash, "h2");
        assert_eq!(history[0].context.prompt.as_deref(), Some("normaliza el email"));
        assert_eq!(history[1].context.rationale.as_deref(), Some("porque valida el email"));
        assert_eq!(store.history("/otro/fichero.ts", "UserService.register").unwrap(), Vec::new());
    }

    #[test]
    fn removed_symbols_keep_their_history() {
        let mut store = Store::open_in_memory().unwrap();
        let deletion = edit("e1", "s1", "2026-10-01T10:00:00Z", "borra remove");
        let outcome = anchored(&[("UserService", "h0")], &[("UserService.remove", "h1")]);
        save(&mut store, 10, &[(&deletion, &outcome)]);
        let history = store.history("/repo/src/user.ts", "UserService.remove").unwrap();
        assert_eq!(history[0].role, SymbolRole::Removed);
    }

    #[test]
    fn activity_counts_edits_and_sessions_per_symbol() {
        let mut store = Store::open_in_memory().unwrap();
        let edits = [
            edit("e1", "s1", "2026-10-01T10:00:00Z", "a"),
            edit("e2", "s1", "2026-10-02T10:00:00Z", "b"),
            edit("e3", "s2", "2026-10-05T10:00:00Z", "c"),
        ];
        let outcome = anchored(&[("UserService.register", "h")], &[]);
        save(&mut store, 10, &[(&edits[0], &outcome), (&edits[1], &outcome), (&edits[2], &outcome)]);
        let activity = store.activity("/repo/src/user.ts").unwrap();
        assert_eq!(
            activity["UserService.register"],
            SymbolActivity { edits: 3, sessions: 2, last_at: Some("2026-10-05T10:00:00Z".into()) }
        );
    }

    #[test]
    fn saving_twice_is_idempotent_and_moves_the_cursor() {
        let mut store = Store::open_in_memory().unwrap();
        let first = edit("e1", "s1", "2026-10-01T10:00:00Z", "a");
        let outcome = anchored(&[("UserService.register", "h")], &[]);
        save(&mut store, 10, &[(&first, &outcome)]);
        save(&mut store, 20, &[(&first, &outcome)]);
        assert_eq!(store.stats().unwrap(), StoreStats { transcripts: 1, sessions: 1, edits: 1, anchored_symbols: 1 });
        assert_eq!(store.cursor("/t/s1.jsonl").unwrap().unwrap().offset, 20);
        assert_eq!(store.cursor("/t/otra.jsonl").unwrap(), None);
    }

    #[test]
    fn unanchored_edits_are_stored_without_symbols() {
        let mut store = Store::open_in_memory().unwrap();
        let readme = edit("e1", "s1", "2026-10-01T10:00:00Z", "docs");
        save(&mut store, 10, &[(&readme, &AnchorOutcome::FileOnly)]);
        assert_eq!(store.stats().unwrap().edits, 1);
        assert_eq!(store.stats().unwrap().anchored_symbols, 0);
    }

    fn new_decision(title: &str, entities: &[&str], status: &str, supersedes: &str) -> NewDecision {
        NewDecision {
            title: title.into(),
            decision: format!("se decide {title}"),
            rationale: "porque sí".into(),
            alternatives: vec!["otra: peor".into()],
            entities: entities.iter().map(|e| (*e).to_owned()).collect(),
            status: status.into(),
            supersedes: supersedes.into(),
            scope: "project".into(),
            scope_path: None,
            replaces: Vec::new(),
        }
    }

    fn batch<'a>(session: &'a str, turns: usize, decisions: &'a [NewDecision]) -> SessionDecisions<'a> {
        SessionDecisions {
            session_id: session,
            project: Some("/repo"),
            extractor: "test:modelo",
            turns,
            decided_at: Some("2026-10-25T10:00:00Z"),
            decisions,
        }
    }

    fn search(store: &Store, text: &str) -> Vec<SearchHit> {
        store.search(&SearchQuery { text: text.into(), limit: 10, ..SearchQuery::default() }).unwrap()
    }

    #[test]
    fn search_finds_requests_by_words_accents_and_split_identifiers() {
        let mut store = Store::open_in_memory().unwrap();
        let first = edit("e1", "s1", "2026-10-01T10:00:00Z", "añade la migración de usuarios");
        let second = edit("e2", "s1", "2026-10-01T10:01:00Z", "añade la migración de usuarios");
        let other = edit("e3", "s2", "2026-10-02T10:00:00Z", "cambia el color del botón");
        let hashed = anchored(&[("UserService.hashPassword", "h1")], &[]);
        save(&mut store, 10, &[(&first, &hashed), (&second, &hashed), (&other, &anchored(&[("Button", "h2")], &[]))]);

        let hits = search(&store, "migracion");
        assert_eq!(hits.len(), 1, "las dos ediciones de la petición se agrupan: {hits:?}");
        let SearchHit::Request { session_id, edits, symbols, snippet, .. } = &hits[0] else { panic!("{hits:?}") };
        assert_eq!((session_id.as_str(), *edits), ("s1", 2));
        assert_eq!(
            symbols,
            &vec![HitSymbol { path: "/repo/src/user.ts".into(), name: "UserService.hashPassword".into() }]
        );
        assert!(snippet.contains("[migración]"), "{snippet}");

        assert_eq!(search(&store, "password").len(), 1, "por las palabras del identificador");
        assert_eq!(search(&store, "bot").len(), 1, "la última palabra vale como prefijo");
        assert_eq!(search(&store, "migración botón"), Vec::new(), "todas las palabras deben aparecer");
        assert_eq!(search(&store, "  "), Vec::new());
    }

    #[test]
    fn search_finds_active_decisions_and_follows_their_changes() {
        let mut store = Store::open_in_memory().unwrap();
        let decisions = [
            new_decision("SQLite en local", &["sqlite"], "accepted", ""),
            new_decision("Postgres en local", &["postgres"], "rejected", ""),
        ];
        store.replace_decisions(&batch("s1", 10, &decisions)).unwrap();
        let titles = |hits: Vec<SearchHit>| -> Vec<String> {
            hits.into_iter()
                .filter_map(|hit| match hit {
                    SearchHit::Decision { decision, .. } => Some(decision.title),
                    SearchHit::Request { .. } => None,
                })
                .collect()
        };
        assert_eq!(titles(search(&store, "local")), vec!["SQLite en local"]);
        let all = store
            .search(&SearchQuery { text: "local".into(), limit: 10, include_inactive: true, ..SearchQuery::default() })
            .unwrap();
        assert_eq!(titles(all).len(), 2);

        // Volver a extraer la sesión sustituye sus decisiones también en el índice.
        store.replace_decisions(&batch("s1", 12, &[new_decision("DuckDB en local", &[], "accepted", "")])).unwrap();
        assert_eq!(titles(search(&store, "local")), vec!["DuckDB en local"]);
        assert_eq!(search(&store, "sqlite"), Vec::new());
    }

    #[test]
    fn edits_saved_before_the_search_index_existed_are_indexed_on_open() {
        let dir = std::env::temp_dir().join(format!("huella-fts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("huella.db");
        let _ = std::fs::remove_file(&path);
        {
            let mut store = Store::open(&path).unwrap();
            let first = edit("e1", "s1", "2026-10-01T10:00:00Z", "valida el email");
            save(&mut store, 10, &[(&first, &anchored(&[("validate", "h1")], &[]))]);
            store.conn.execute("DELETE FROM edit_fts", []).unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(search(&store, "email").len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn semantic_search_adds_what_words_miss_and_keeps_filters() {
        let mut store = Store::open_in_memory().unwrap();
        let first = edit("e1", "s1", "2026-10-01T10:00:00Z", "limita los intentos de inicio de sesión");
        let second = edit("e2", "s2", "2026-10-02T10:00:00Z", "cambia el color del botón");
        save(
            &mut store,
            10,
            &[(&first, &anchored(&[("login", "h1")], &[])), (&second, &anchored(&[("Button", "h2")], &[]))],
        );
        let mut rejected = new_decision("Postgres en local", &[], "rejected", "");
        rejected.decision = "Base de datos de servidor".into();
        store.replace_decisions(&batch("s1", 10, &[rejected])).unwrap();

        let pending = store.pending_embeddings("m", 100).unwrap();
        assert_eq!(pending.len(), 3, "dos peticiones y una decisión: {pending:?}");
        // Vectores de pega: el de la petición de intentos apunta a [1, 0, 0].
        let vector = |p: &PendingEmbedding| match () {
            () if p.text.contains("intentos") => vec![1.0, 0.0, 0.0],
            () if p.text.contains("Postgres") => vec![0.9, 0.1, 0.0],
            () => vec![0.0, 1.0, 0.0],
        };
        let items: Vec<_> = pending.iter().map(|p| (p, vector(p))).collect();
        store.save_embeddings("m", &items).unwrap();
        assert_eq!(store.pending_embeddings("m", 100).unwrap(), Vec::new());
        assert_eq!(store.pending_embeddings("otro", 100).unwrap().len(), 3, "cada modelo tiene sus vectores");

        // «rate limit» no aparece en el texto, pero su vector se parece.
        let query = SearchQuery { text: "rate limit".into(), limit: 5, ..SearchQuery::default() };
        let semantic = SemanticQuery { model: "m", vector: &[2.0, 0.0, 0.0] };
        let hits = store.search_with(&query, Some(semantic)).unwrap();
        let SearchHit::Request { session_id, .. } = &hits[0] else { panic!("{hits:?}") };
        assert_eq!(session_id, "s1");
        assert!(
            !hits.iter().any(|hit| matches!(hit, SearchHit::Decision { .. })),
            "la decisión descartada no sale aunque se parezca"
        );
        assert_eq!(store.search(&query).unwrap(), Vec::new(), "sin vector, solo palabras");
        let other_model = SemanticQuery { model: "otro", vector: &[1.0, 0.0, 0.0] };
        assert_eq!(store.search_with(&query, Some(other_model)).unwrap(), Vec::new());
    }

    #[test]
    fn secrets_already_stored_are_redacted_when_the_store_opens() {
        let dir = std::env::temp_dir().join(format!("huella-redact-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("huella.db");
        let _ = std::fs::remove_file(&path);
        {
            let mut store = Store::open(&path).unwrap();
            let leaked =
                edit("e1", "s1", "2026-10-01T10:00:00Z", "usa HUELLA_LLM_API_KEY=a8f3k2j9d0s7q1w4e6r5 para probar");
            save(&mut store, 10, &[(&leaked, &anchored(&[("validate", "h1")], &[]))]);
            // Simula una base guardada antes de existir la redacción.
            store.conn.execute("UPDATE edit SET prompt = 'usa HUELLA_LLM_API_KEY=a8f3k2j9d0s7q1w4e6r5'", []).unwrap();
            store.conn.execute("DELETE FROM redaction_state", []).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let prompt: String = store.conn.query_row("SELECT prompt FROM edit", [], |row| row.get(0)).unwrap();
        assert_eq!(prompt, "usa HUELLA_LLM_API_KEY=[secreto]");
        assert_eq!(search(&store, "a8f3k2j9d0s7q1w4e6r5"), Vec::new(), "tampoco en el índice de búsqueda");
        assert_eq!(search(&store, "HUELLA_LLM_API_KEY").len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verdicts_count_as_reviewed_and_feed_the_inbox() {
        let store = Store::open_in_memory().unwrap();
        store.set_step_verdict("s1", "k1", "h1", Some(Verdict::Ok)).unwrap();
        store.set_step_verdict("s1", "k2", "h2", Some(Verdict::Change)).unwrap();
        assert_eq!(store.review_marks("s1").unwrap().len(), 2, "un veredicto es una marca de revisado");
        assert_eq!(store.review_verdicts("s1").unwrap()["k2"].verdict, Verdict::Change);

        let id = store
            .add_comment(&NewComment {
                session_id: "s1",
                step_key: "k2",
                path: "/repo/a.ts",
                symbol: Some("validate"),
                quote: Some("if (!email) return;"),
                body: "debería lanzar un error, no salir en silencio",
            })
            .unwrap();
        store.set_review_status("s1", Some("changes_requested"), Some(7)).unwrap();
        let state = &store.review_states().unwrap()["s1"];
        assert_eq!(
            (state.status.as_str(), state.steps, state.reviewed, state.open_comments),
            ("changes_requested", Some(7), 2, 1)
        );

        assert!(store.set_comment_status(id, "resolved", Some("ya lanza ValidationError")).unwrap());
        let comment = &store.comments("s1").unwrap()[0];
        assert_eq!(
            (comment.status.as_str(), comment.resolution.as_deref()),
            ("resolved", Some("ya lanza ValidationError"))
        );
        assert!(comment.resolved_at.is_some());
        assert_eq!(store.review_states().unwrap()["s1"].open_comments, 0);

        store.set_step_verdict("s1", "k1", "h1", None).unwrap();
        assert_eq!(store.review_marks("s1").unwrap().len(), 1);
    }

    #[test]
    fn comments_and_questions_are_stored_without_secrets() {
        let store = Store::open_in_memory().unwrap();
        let comment = NewComment {
            session_id: "s1",
            step_key: "k",
            path: "/repo/a.ts",
            symbol: None,
            quote: None,
            body: "no dejes API_KEY=a8f3k2j9d0s7q1w4e6r5 en el código",
        };
        store.add_comment(&comment).unwrap();
        assert_eq!(store.comments("s1").unwrap()[0].body, "no dejes API_KEY=[secreto] en el código");
        store
            .add_question("s1", Some("k"), "¿por qué un bucle?", "Porque la lista es pequeña.", "test:modelo")
            .unwrap();
        let questions = store.questions("s1").unwrap();
        assert_eq!(
            (questions[0].question.as_str(), questions[0].model.as_str()),
            ("¿por qué un bucle?", "test:modelo")
        );
    }

    #[test]
    fn edits_after_a_moment_are_grouped_by_session() {
        let mut store = Store::open_in_memory().unwrap();
        let old = edit("e1", "s1", "2026-10-01T10:00:00Z", "crea");
        let later = edit("e2", "s2", "2026-10-03T10:00:00Z", "corrige");
        save(&mut store, 10, &[(&old, &anchored(&[("a", "h1")], &[])), (&later, &anchored(&[("a", "h2")], &[]))]);
        let after = store.edits_after("2026-10-02T00:00:00Z", &["/repo/src/user.ts".to_owned()]).unwrap();
        assert_eq!(
            after,
            vec![("s2".to_owned(), vec!["/repo/src/user.ts".to_owned()], "2026-10-03T10:00:00Z".to_owned())]
        );
    }

    #[test]
    fn identifiers_split_into_words() {
        assert_eq!(split_identifier("UserService.hashPassword"), "User Service hash Password");
        assert_eq!(split_identifier("parse_v2Config"), "parse v2 Config");
    }

    fn status_of(store: &Store, title: &str) -> (String, Option<String>) {
        let all = store.decisions(&DecisionFilter { include_inactive: true, ..DecisionFilter::default() }).unwrap();
        let found = all.into_iter().find(|d| d.title == title).unwrap();
        (found.status, found.superseded_by)
    }

    #[test]
    fn a_later_session_supersedes_earlier_decisions_and_survives_reextraction() {
        let mut store = Store::open_in_memory().unwrap();
        let sqlite = [new_decision("SQLite en local", &["sqlite"], "accepted", "")];
        store.replace_decisions(&batch("s1", 10, &sqlite)).unwrap();
        let old_uid = decision_uid("s1", "SQLite en local");

        let mut duckdb = new_decision("DuckDB en local", &["duckdb"], "accepted", "");
        duckdb.replaces = vec![old_uid.clone()];
        store.replace_decisions(&batch("s2", 10, std::slice::from_ref(&duckdb))).unwrap();
        assert_eq!(status_of(&store, "SQLite en local"), ("superseded".into(), Some("DuckDB en local".into())));

        // Volver a extraer la sesión antigua no la resucita: el reemplazo es de la nueva.
        store.replace_decisions(&batch("s1", 12, &sqlite)).unwrap();
        assert_eq!(status_of(&store, "SQLite en local").0, "superseded");

        // Si la nueva deja de reemplazarla, vuelve a estar vigente.
        duckdb.replaces.clear();
        store.replace_decisions(&batch("s2", 12, &[duckdb])).unwrap();
        assert_eq!(status_of(&store, "SQLite en local"), ("accepted".into(), None));
    }

    #[test]
    fn only_a_taken_decision_supersedes_another_session() {
        let mut store = Store::open_in_memory().unwrap();
        store.replace_decisions(&batch("s1", 10, &[new_decision("SQLite en local", &[], "accepted", "")])).unwrap();
        let mut proposal = new_decision("Quizá DuckDB", &[], "proposed", "");
        proposal.replaces = vec![decision_uid("s1", "sqlite en local")];
        store.replace_decisions(&batch("s2", 10, &[proposal])).unwrap();
        assert_eq!(status_of(&store, "SQLite en local").0, "accepted");
    }

    #[test]
    fn a_status_set_by_hand_wins_and_survives_reextraction() {
        let mut store = Store::open_in_memory().unwrap();
        let decisions = [new_decision("SQLite en local", &[], "accepted", "")];
        store.replace_decisions(&batch("s1", 10, &decisions)).unwrap();
        let uid = &store.decisions_by_uid(&decision_uid("s1", "SQLite en local")[..6]).unwrap()[0].uid;
        store.set_decision_status(uid, Some("rejected")).unwrap();
        store.replace_decisions(&batch("s1", 12, &decisions)).unwrap();
        let found = &store.decisions_by_uid(uid).unwrap()[0];
        assert_eq!((found.status.as_str(), found.overridden), ("rejected", true));
        assert_eq!(store.decisions(&DecisionFilter::default()).unwrap(), Vec::new());
        store.set_decision_status(uid, None).unwrap();
        assert_eq!(status_of(&store, "SQLite en local").0, "accepted");
    }

    #[test]
    fn decisions_of_the_person_apply_to_every_project() {
        let mut store = Store::open_in_memory().unwrap();
        let mut spanish = new_decision("Commits en español", &[], "accepted", "");
        spanish.scope = "user".into();
        store
            .replace_decisions(&batch("s1", 10, &[spanish, new_decision("SQLite en local", &[], "accepted", "")]))
            .unwrap();
        let elsewhere = DecisionFilter { project: Some("/otro".into()), ..DecisionFilter::default() };
        let titles: Vec<String> = store.decisions(&elsewhere).unwrap().into_iter().map(|d| d.title).collect();
        assert_eq!(titles, vec!["Commits en español"]);
        let only_user = DecisionFilter { scope: Some("user".into()), ..DecisionFilter::default() };
        assert_eq!(store.decisions(&only_user).unwrap().len(), 1);
    }

    #[test]
    fn later_decisions_supersede_earlier_ones_in_the_same_session() {
        let mut store = Store::open_in_memory().unwrap();
        let decisions = [
            new_decision("TypeScript para el MVP", &["typescript"], "accepted", ""),
            new_decision("Rust para todo el producto", &["rust", "python"], "accepted", "typescript para el mvp"),
        ];
        store.replace_decisions(&batch("s1", 10, &decisions)).unwrap();

        let active = store.decisions(&DecisionFilter::default()).unwrap();
        assert_eq!(active.iter().map(|d| d.title.as_str()).collect::<Vec<_>>(), vec!["Rust para todo el producto"]);
        assert_eq!(active[0].entities, vec!["python", "rust"]);
        assert_eq!(active[0].alternatives, vec!["otra: peor"]);

        let all = store.decisions(&DecisionFilter { include_inactive: true, ..DecisionFilter::default() }).unwrap();
        let replaced = all.iter().find(|d| d.title == "TypeScript para el MVP").unwrap();
        assert_eq!(
            (replaced.status.as_str(), replaced.superseded_by.as_deref()),
            ("superseded", Some("Rust para todo el producto"))
        );
    }

    #[test]
    fn decisions_filter_by_entity_and_project() {
        let mut store = Store::open_in_memory().unwrap();
        let decisions = [
            new_decision("SQLite local", &["sqlite"], "accepted", ""),
            new_decision("LSP síncrono", &["lsp"], "accepted", ""),
        ];
        store.replace_decisions(&batch("s1", 4, &decisions)).unwrap();
        let by_entity = DecisionFilter { entity: Some(" SQLite ".into()), ..DecisionFilter::default() };
        assert_eq!(store.decisions(&by_entity).unwrap().len(), 1);
        let other_project = DecisionFilter { project: Some("/otro".into()), ..DecisionFilter::default() };
        assert_eq!(store.decisions(&other_project).unwrap(), Vec::new());
    }

    #[test]
    fn re_extraction_replaces_a_session_and_records_its_size() {
        let mut store = Store::open_in_memory().unwrap();
        assert_eq!(store.extracted_turns("s1").unwrap(), None);
        store.replace_decisions(&batch("s1", 4, &[new_decision("A", &[], "accepted", "")])).unwrap();
        store.replace_decisions(&batch("s1", 9, &[new_decision("B", &[], "accepted", "")])).unwrap();
        assert_eq!(store.extracted_turns("s1").unwrap(), Some(9));
        let titles: Vec<String> =
            store.decisions(&DecisionFilter::default()).unwrap().into_iter().map(|d| d.title).collect();
        assert_eq!(titles, vec!["B"]);
    }

    #[test]
    fn review_marks_remember_the_reviewed_content() {
        let store = Store::open_in_memory().unwrap();
        store.set_review_mark("s1", "a.ts#f#Flow", "h1", true).unwrap();
        store.set_review_mark("s1", "a.ts#g#Flow", "h2", true).unwrap();
        store.set_review_mark("s1", "a.ts#f#Flow", "h3", true).unwrap();
        store.set_review_mark("s1", "a.ts#g#Flow", "h2", false).unwrap();
        let marks = store.review_marks("s1").unwrap();
        assert_eq!(marks.len(), 1);
        assert_eq!(marks["a.ts#f#Flow"], "h3");
        assert!(store.review_marks("s2").unwrap().is_empty());
    }

    #[test]
    fn review_workspaces_are_remembered_per_session() {
        let store = Store::open_in_memory().unwrap();
        let workspace = ReviewWorkspace {
            session_id: "s1".into(),
            repo: "/repo".into(),
            path: "/repo/.claude/worktrees/huella-review-s1".into(),
            branch: "huella/review-s1".into(),
        };
        store.save_review_workspace(&workspace).unwrap();
        assert_eq!(store.review_workspace("s1").unwrap(), Some(workspace));
        store.delete_review_workspace("s1").unwrap();
        assert_eq!(store.review_workspace("s1").unwrap(), None);
    }

    #[test]
    fn there_is_at_most_one_active_review() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.active_review().unwrap(), None);
        store.set_active_review(Some("s1")).unwrap();
        store.set_active_review(Some("s2")).unwrap();
        assert_eq!(store.active_review().unwrap().as_deref(), Some("s2"));
        store.set_active_review(None).unwrap();
        assert_eq!(store.active_review().unwrap(), None);
    }

    #[test]
    fn narrations_are_stored_per_turn_and_replaced() {
        let store = Store::open_in_memory().unwrap();
        let first = StoredNarration { input_hash: "h1".into(), model: "m".into(), narration: "{}".into() };
        store.save_narration("s1", 0, &first).unwrap();
        let second = StoredNarration { input_hash: "h2".into(), ..first.clone() };
        store.save_narration("s1", 0, &second).unwrap();
        store.save_narration("s1", 3, &first).unwrap();
        let stored = store.narrations("s1").unwrap();
        assert_eq!((stored.len(), stored[&0].input_hash.as_str()), (2, "h2"));
    }

    #[test]
    fn declarations_are_kept_per_file_and_redacted() {
        let store = Store::open_in_memory().unwrap();
        let entry = Declaration {
            id: 0,
            recorded_at: String::new(),
            path: "/r/a.ts".into(),
            symbol: Some("login".into()),
            start_line: 3,
            end_line: 9,
            snapshot: "function login() {}".into(),
            repo: Some("/r".into()),
            branch: Some("feature/DENMS-1".into()),
            kind: "decision".into(),
            summary: "Comparo con bcrypt; la clave sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789 no va aquí".into(),
            how: Some("Lee el hash y lo compara".into()),
            alternatives: vec![Alternative { option: "argon2".into(), why_not: "no está en el proyecto".into() }],
            assumptions: vec!["el hash ya existe".into()],
            unverified: vec!["con contraseñas vacías".into()],
            confidence: Some("medium".into()),
            review_hint: Some("Mira el caso sin usuario".into()),
        };
        let first = store.add_declaration(&entry).unwrap();
        let second = store.add_declaration(&Declaration { kind: "risk".into(), ..entry.clone() }).unwrap();
        store.add_declaration(&Declaration { path: "/r/b.ts".into(), ..entry.clone() }).unwrap();
        let found = store.declarations("/r/a.ts").unwrap();
        assert_eq!(found.iter().map(|d| d.id).collect::<Vec<_>>(), vec![second, first]);
        assert!(!found[0].summary.contains("sk-ant-api03"), "{}", found[0].summary);
        assert_eq!(found[1].alternatives[0].option, "argon2");
        assert_eq!(found[1].unverified, vec!["con contraseñas vacías".to_owned()]);
    }

    #[test]
    fn tasks_keep_their_repositories_and_targets() {
        let store = Store::open_in_memory().unwrap();
        store.save_task("DENMS-1", Some("Filtros"), "Revisar los filtros de auditoría").unwrap();
        let repo = |name: &str, target: Option<&str>| TaskRepo {
            repo: format!("/w/{name}"),
            branch: "feature/DENMS-1".into(),
            target: target.map(str::to_owned),
        };
        store.set_task_repo("DENMS-1", &repo("api", None)).unwrap();
        store.set_task_repo("DENMS-1", &repo("billing", Some("sprint/42"))).unwrap();
        store.set_task_repo("DENMS-1", &repo("api", Some("sprint/42"))).unwrap();
        assert_eq!(
            store.task_repos("DENMS-1").unwrap(),
            vec![repo("api", Some("sprint/42")), repo("billing", Some("sprint/42"))]
        );
        store.save_task("DENMS-1", Some("Filtros de auditoría"), "otra").unwrap();
        store.set_task_branch("DENMS-1", Some("feature/filtros")).unwrap();
        let task = store.task("DENMS-1").unwrap().unwrap();
        assert_eq!((task.title.as_deref(), task.description.as_str()), (Some("Filtros de auditoría"), "otra"));
        assert_eq!(task.branch.as_deref(), Some("feature/filtros"));
        assert!(store.remove_task_repo("DENMS-1", "/w/billing").unwrap());
        assert_eq!(store.tasks().unwrap().len(), 1);
        assert!(store.delete_task("DENMS-1").unwrap());
        assert_eq!(store.task_repos("DENMS-1").unwrap(), Vec::new());
        assert_eq!(store.task("DENMS-1").unwrap(), None);
    }

    #[test]
    fn declared_storylines_are_found_from_any_repository_they_touch() {
        let mut store = Store::open_in_memory().unwrap();
        let both = vec![
            ("/w/api/.git".to_owned(), "feature/A-1".to_owned()),
            ("/w/billing/.git".to_owned(), "feature/A-1".to_owned()),
        ];
        let first = store.add_declared_storyline(r#"{"summary":"uno"}"#, &both).unwrap();
        assert_eq!(store.latest_declared_storyline("/w/billing/.git", "feature/A-1").unwrap().unwrap().id, first);
        let second = store.add_declared_storyline(r#"{"summary":"dos"}"#, &both[..1]).unwrap();
        assert_eq!(store.latest_declared_storyline("/w/api/.git", "feature/A-1").unwrap().unwrap().id, second);
        assert_eq!(store.latest_declared_storyline("/w/billing/.git", "feature/A-1").unwrap().unwrap().id, first);
        assert_eq!(store.latest_declared_storyline("/w/api/.git", "main").unwrap(), None);
    }

    #[test]
    fn storylines_are_replaced_per_review() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.storyline("task:A-1").unwrap(), None);
        let first = StoredStoryline { input_hash: "h1".into(), model: "m".into(), storyline: "{}".into() };
        store.save_storyline("task:A-1", &first).unwrap();
        store.save_storyline("task:A-1", &StoredStoryline { input_hash: "h2".into(), ..first }).unwrap();
        assert_eq!(store.storyline("task:A-1").unwrap().unwrap().input_hash, "h2");
    }

    #[test]
    fn checkpoints_are_replaced_per_session() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.checkpoint("s1").unwrap(), None);
        let mut requests = Store::open_in_memory().unwrap();
        requests.save_record_requests("s1", &[("paso".into(), "h1".into()), ("guion".into(), "c1".into())]).unwrap();
        requests.save_record_requests("s1", &[("paso".into(), "h2".into())]).unwrap();
        // Lo que se entiende de cada paso y la explicación, por revisión.
        requests.set_understanding("task:T-1", "a#f", "h1", Some("doubt")).unwrap();
        requests.set_understanding("task:T-1", "a#f", "h2", Some("clear")).unwrap();
        requests.set_understanding("task:T-1", "a#g", "h1", Some("doubt")).unwrap();
        requests.set_understanding("task:T-1", "a#g", "h1", None).unwrap();
        let understood = requests.understandings("task:T-1").unwrap();
        assert_eq!(understood.len(), 1);
        assert_eq!(understood["a#f"], ("h2".to_owned(), "clear".to_owned()));
        requests.save_review_explanation("task:T-1", "", Some("cambio trivial")).unwrap();
        requests.save_review_explanation("task:T-1", "Recorta el email al guardarlo.", None).unwrap();
        let (text, skipped, _) = requests.review_explanation("task:T-1").unwrap().unwrap();
        assert_eq!((text.as_str(), skipped), ("Recorta el email al guardarlo.", None));
        assert_eq!(requests.review_explanation("otra").unwrap(), None);
        // Lo conocido de otras revisiones: lo entendido (y lo aprobado), nunca la revisión actual ni las dudas.
        requests.set_understanding("task:T-2", "a#h", "h1", Some("doubt")).unwrap();
        let known = requests.known_steps("task:T-2").unwrap();
        assert_eq!(
            known.iter().map(|(review, key, _)| (review.as_str(), key.as_str())).collect::<Vec<_>>(),
            vec![("task:T-1", "a#f")]
        );
        assert!(requests.known_steps("task:T-1").unwrap().is_empty(), "la propia revisión no cuenta");
        // El tiempo de cada momento se va sumando.
        requests.add_review_time("task:T-1", "walk", 90).unwrap();
        requests.add_review_time("task:T-1", "walk", 30).unwrap();
        requests.add_review_time("task:T-1", "orient", 20).unwrap();
        let times = requests.review_times("task:T-1").unwrap();
        assert_eq!((times["walk"], times["orient"]), (120, 20));
        requests.add_review_time("task:T-2", "walk", 60).unwrap();
        assert_eq!(requests.all_review_times().unwrap()["walk"], (180, 2), "en total y en cuántas revisiones");
        let doubts: Vec<String> = requests.doubt_steps().unwrap().into_iter().map(|(_, key, _)| key).collect();
        assert_eq!(doubts, vec!["a#h".to_owned()]);
        let asked = requests.record_requests("s1").unwrap();
        assert_eq!((asked["paso"].as_str(), asked["guion"].as_str()), ("h2", "c1"));
        assert!(requests.record_requests("otra").unwrap().is_empty());
        store.save_checkpoint("s1", StoredCheckpoint { must_total: 4, must_pending: 3 }).unwrap();
        store.save_checkpoint("s1", StoredCheckpoint { must_total: 5, must_pending: 1 }).unwrap();
        assert_eq!(store.checkpoint("s1").unwrap(), Some(StoredCheckpoint { must_total: 5, must_pending: 1 }));
    }

    #[test]
    fn guides_keep_their_checks_until_they_are_regenerated() {
        let store = Store::open_in_memory().unwrap();
        assert!(!store.set_guide_check("s1", "k", 0, true).unwrap());
        store.save_guide("s1", "k", "h1", "m", "{}").unwrap();
        assert!(store.set_guide_check("s1", "k", 2, true).unwrap());
        store.set_guide_check("s1", "k", 0, true).unwrap();
        store.set_guide_check("s1", "k", 2, false).unwrap();
        assert_eq!(store.guides("s1").unwrap()["k"].checked, vec![0]);
        store.save_guide("s1", "k", "h2", "m", "{}").unwrap();
        let guide = &store.guides("s1").unwrap()["k"];
        assert_eq!((guide.input_hash.as_str(), guide.checked.len()), ("h2", 0));
    }

    #[test]
    fn reopening_a_file_keeps_data_and_rejects_newer_schemas() {
        let dir = std::env::temp_dir().join(format!("huella-store-{}", std::process::id()));
        let path = dir.join("nested/huella.db");
        {
            let mut store = Store::open(&path).unwrap();
            let first = edit("e1", "s1", "2026-10-01T10:00:00Z", "a");
            save(&mut store, 10, &[(&first, &AnchorOutcome::NoChange)]);
        }
        assert_eq!(Store::open(&path).unwrap().stats().unwrap().edits, 1);
        Connection::open(&path).unwrap().pragma_update(None, "user_version", 99).unwrap();
        assert!(matches!(Store::open(&path), Err(StoreError::NewerSchema { found: 99, .. })));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn code_questions_are_kept_per_file_and_redacted() {
        let store = Store::open_in_memory().unwrap();
        let new = NewCodeQuestion {
            path: "/r/a.ts",
            start_line: 3,
            end_line: 5,
            quote: "const key = 'API_KEY=a8f3k2j9d0s7q1w4e6r5';",
            question: "¿Por qué está aquí la clave?",
            answer: "Porque API_KEY=a8f3k2j9d0s7q1w4e6r5 se leía antes del entorno.",
            model: "fake:1",
            removed: "",
        };
        let id = store.add_code_question(&new).unwrap();
        store.add_code_question(&NewCodeQuestion { path: "/r/b.ts", ..new }).unwrap();
        let found = store.code_questions("/r/a.ts").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].start_line, found[0].end_line), (3, 5));
        assert!(!found[0].quote.contains("a8f3k2j9") && !found[0].answer.contains("a8f3k2j9"));
        assert!(store.delete_code_question(id).unwrap());
        assert_eq!(store.code_questions("/r/a.ts").unwrap(), Vec::new());
    }

    #[test]
    fn checks_are_remembered_and_count_their_terms_once() {
        let mut store = Store::open_in_memory().unwrap();
        let terms = vec![("Semilla".to_owned(), "fija el azar".to_owned())];
        store.record_check("task:A", "¿misma mazmorra?", "no", &terms).unwrap();
        assert_eq!(store.learned_terms().unwrap(), vec![("semilla".into(), "fija el azar".into(), 0, 1)]);
        // Se corrige: la respuesta anterior se descuenta.
        store.record_check("task:A", "¿misma mazmorra?", "yes", &terms).unwrap();
        assert_eq!(store.learned_terms().unwrap(), vec![("semilla".into(), "fija el azar".into(), 1, 0)]);
        store.record_check("task:B", "otra", "yes", &terms).unwrap();
        assert_eq!(store.learned_terms().unwrap()[0].2, 2);
        assert_eq!(store.checks("task:A").unwrap(), vec![("¿misma mazmorra?".into(), "yes".into())]);
    }

    #[test]
    fn code_explanations_replace_the_same_code_and_are_redacted() {
        let store = Store::open_in_memory().unwrap();
        let new = NewCodeExplanation {
            path: "/r/a.ts",
            kind: "rules",
            symbol: Some("Pedidos.reservar"),
            start_line: 3,
            end_line: 9,
            quote: "reservar() {}",
            code_hash: "h1",
            content: r#"{"rules": [{"when": "API_KEY=a8f3k2j9d0s7q1w4e6r5"}]}"#,
            model: "fake:1",
        };
        store.add_code_explanation(&new).unwrap();
        let id = store.add_code_explanation(&NewCodeExplanation { content: "{}", ..new }).unwrap();
        store.add_code_explanation(&NewCodeExplanation { kind: "walk", ..new }).unwrap();
        store.add_code_explanation(&NewCodeExplanation { code_hash: "h2", ..new }).unwrap();
        let found = store.code_explanations("/r/a.ts").unwrap();
        assert_eq!(found.len(), 3, "la del mismo código y tipo se sustituye");
        let latest = store.code_explanation_for("/r/a.ts", "rules", "h1").unwrap().unwrap();
        assert_eq!((latest.id, latest.content.as_str()), (id, "{}"));
        assert!(found.iter().all(|e| !e.content.contains("a8f3k2j9")));
        assert!(store.delete_code_explanation(id).unwrap());
        assert!(store.code_explanation_for("/r/a.ts", "rules", "h1").unwrap().is_none());
    }

    #[test]
    fn schema_status_reads_without_migrating_and_backups_are_readable() {
        let dir = std::env::temp_dir().join(format!("huella-store-backup-{}", std::process::id()));
        let path = dir.join("huella.db");
        assert_eq!(Store::schema_status(&path).unwrap(), None);
        {
            let mut store = Store::open(&path).unwrap();
            let first = edit("e1", "s1", "2026-10-01T10:00:00Z", "a");
            save(&mut store, 10, &[(&first, &AnchorOutcome::NoChange)]);
        }
        let current = Store::schema_status(&path).unwrap().unwrap();
        assert!(!current.needs_migration() && !current.is_newer());

        // Un fichero antiguo se informa como pendiente de migrar y sigue sin migrar.
        Connection::open(&path).unwrap().pragma_update(None, "user_version", 3).unwrap();
        let old = Store::schema_status(&path).unwrap().unwrap();
        assert!(old.needs_migration());
        assert_eq!(Store::schema_status(&path).unwrap().unwrap().found, 3);

        let copy = dir.join("huella.copia.db");
        Store::backup(&path, &copy).unwrap();
        assert_eq!(Store::schema_status(&copy).unwrap().unwrap().found, 3);
        assert!(Store::backup(&path, &copy).is_err(), "no pisa una copia anterior");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
