//! `huella ui`: la aplicación local de Huella (buscar, decisiones, revisión
//! de sesiones y estado), servida desde el propio binario.
//!
//! La interfaz es una aplicación web compilada en `ui/dist` e incrustada en el
//! ejecutable. Solo escucha en 127.0.0.1, rechaza cualquier `Host` que no sea
//! el suyo (así una web externa no puede llegar a ella con un DNS que apunte a
//! 127.0.0.1) y la API exige el token de esta ejecución en una cabecera, que
//! una web de otro origen no puede enviar sin permiso. Las tareas largas
//! (indexar, vectores, extraer decisiones, medir refactors) corren en hilos con
//! su propia conexión a la base de datos y la interfaz consulta su progreso.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use huella_engine::lineage::{Link, read_from_disk};
use huella_engine::triage::{Assessment, Level, assess};
use huella_review::SessionReview;
use huella_review::flow::FlowStep;
use huella_store::{DecisionFilter, FoundBy, HistoryEntry, SearchHit, SearchQuery, Store, StoredDecision, SymbolRole};
use serde::Serialize;
use serde_json::{Value, json};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::ModelArgs;
use crate::web::Editor;

#[derive(rust_embed::Embed)]
#[folder = "../../ui/dist"]
struct Assets;

/// Puerto por defecto de `huella ui`.
pub const DEFAULT_PORT: u16 = 4848;
/// Puerto del servidor de desarrollo de Vite (`pnpm dev` en `ui/`).
const VITE_PORT: u16 = 5173;
const SEARCH_LIMIT: usize = 30;
const JOBS: [&str; 4] = ["index", "embed", "refactors", "extract"];

pub struct Options {
    pub port: u16,
    pub open_browser: bool,
    pub editor: Editor,
    /// Acepta también el servidor de desarrollo de Vite, que reenvía `/api`.
    pub dev: bool,
    pub db: PathBuf,
    pub sources: huella_engine::Sources,
    pub model: ModelArgs,
}

pub(crate) struct App {
    store: Store,
    db: PathBuf,
    sources: huella_engine::Sources,
    editor: Editor,
    token: String,
    allowed_hosts: Vec<String>,
    jobs: Jobs,
    model: ModelArgs,
    /// La última revisión cargada: reconstruirla relee las transcripciones.
    review: Option<(SessionReview, Vec<FlowStep>)>,
    /// Actividad de la sesión cargada: la evidencia de cada paso.
    activity: Vec<huella_core::Activity>,
    /// Impacto de la sesión cargada, que recorre el proyecto: se calcula una vez.
    impact: Option<Value>,
    /// Si la revisión cargada es de una tarea, cómo está cada repositorio.
    task_repos: Option<Vec<huella_engine::task::RepoSync>>,
    /// En una tarea, cómo estaban sus ramas al cargar la revisión: si cambian
    /// (un commit nuevo), la de memoria ya no vale.
    review_stamp: Option<String>,
    /// Cobertura en curso por sesión: `None` mientras se calcula, o el error.
    covering: Arc<Mutex<HashMap<String, Option<String>>>>,
    /// Guías en curso por sesión.
    guiding: Arc<Mutex<HashMap<String, Guiding>>>,
    /// Guiones en curso por revisión: `None` mientras se escribe, o el error.
    storylining: Arc<Mutex<HashMap<String, Storylining>>>,
    /// Contrastes del guion con el código en curso, por revisión.
    auditing: Arc<Mutex<HashMap<String, Storylining>>>,
    /// Recorridos guiados en curso, por revisión.
    walking: Arc<Mutex<HashMap<String, Storylining>>>,
    /// Preguntas que el modelo aún está respondiendo, por sesión.
    asking: Asking,
    /// Preguntas sobre código que el modelo aún está respondiendo.
    code_asking: Arc<Mutex<Vec<PendingCodeAsk>>>,
    /// Explicaciones a fondo («Profundizar aquí») que el modelo aún está escribiendo.
    code_explaining: Arc<Mutex<Vec<PendingExplain>>>,
    /// Guías de símbolos («Entender este símbolo») en curso.
    understanding: Arc<Mutex<Vec<PendingGuide>>>,
    /// La última prueba de conexión con el modelo, desde Ajustes.
    probing: crate::settings::Probing,
}

/// Una pregunta sobre código en curso o que falló.
#[derive(Debug, Clone, Serialize)]
struct PendingCodeAsk {
    /// Ruta normalizada del fichero.
    path: String,
    quote: String,
    question: String,
    error: Option<String>,
}

/// Una explicación a fondo en curso o que falló.
#[derive(Debug, Clone, Serialize)]
struct PendingExplain {
    /// Ruta normalizada del fichero.
    path: String,
    quote: String,
    /// `walk` o `rules`.
    depth: String,
    error: Option<String>,
}

/// Una guía de símbolo en curso o que falló, con cuántos métodos van resumidos.
#[derive(Debug, Clone, Serialize)]
struct PendingGuide {
    /// Ruta normalizada del fichero.
    path: String,
    symbol: String,
    done: usize,
    total: usize,
    error: Option<String>,
}

/// Una pregunta a la sesión en curso o que falló.
#[derive(Debug, Clone, Serialize)]
struct PendingAsk {
    question: String,
    step: Option<usize>,
    /// Si el modelo falló, por qué.
    error: Option<String>,
}

type Asking = Arc<Mutex<HashMap<String, Vec<PendingAsk>>>>;

/// Un guion que un hilo está escribiendo (por partes si no cabe de una vez), o su error.
#[derive(Debug, Clone, Default, Serialize)]
struct Storylining {
    running: bool,
    /// Parte en curso y cuántas hay (la última junta las anteriores).
    part: Option<(usize, usize)>,
    error: Option<String>,
}

/// Guías de una sesión que un hilo está generando, una a una.
#[derive(Debug, Clone, Default, Serialize)]
struct Guiding {
    /// Claves de los pasos que faltan, la primera en curso.
    pending: Vec<String>,
    /// Pasos que fallaron, con el porqué.
    errors: Vec<String>,
}

/// Estado de una tarea en segundo plano.
#[derive(Debug, Clone, Default, Serialize)]
struct Job {
    /// `idle`, `running`, `done` o `failed`.
    state: &'static str,
    message: Option<String>,
    done: usize,
    total: usize,
    result: Option<Value>,
    /// Segundos desde 1970 en que terminó.
    finished_at: Option<u64>,
}

type Jobs = Arc<Mutex<BTreeMap<String, Job>>>;

impl App {
    /// Estado de la aplicación, sin red: el servidor le añade su token y sus
    /// `Host` permitidos; el escritorio lo usa tal cual.
    pub(crate) fn new(
        store: Store,
        db: PathBuf,
        sources: huella_engine::Sources,
        editor: Editor,
        model: ModelArgs,
    ) -> Self {
        let jobs: Jobs = Arc::new(Mutex::new(JOBS.iter().map(|kind| ((*kind).to_owned(), idle())).collect()));
        Self {
            store,
            db,
            sources,
            editor,
            token: String::new(),
            allowed_hosts: Vec::new(),
            jobs,
            model,
            review: None,
            activity: Vec::new(),
            impact: None,
            task_repos: None,
            review_stamp: None,
            covering: Arc::new(Mutex::new(HashMap::new())),
            guiding: Arc::new(Mutex::new(HashMap::new())),
            storylining: Arc::new(Mutex::new(HashMap::new())),
            auditing: Arc::new(Mutex::new(HashMap::new())),
            walking: Arc::new(Mutex::new(HashMap::new())),
            asking: Arc::new(Mutex::new(HashMap::new())),
            code_asking: Arc::new(Mutex::new(Vec::new())),
            code_explaining: Arc::new(Mutex::new(Vec::new())),
            understanding: Arc::new(Mutex::new(Vec::new())),
            probing: Arc::default(),
        }
    }

    pub(crate) fn db(&self) -> &Path {
        &self.db
    }

    pub(crate) fn sources(&self) -> &huella_engine::Sources {
        &self.sources
    }
}

/// Respuesta independiente del transporte: la escribe el servidor HTTP o la
/// devuelve el protocolo propio de la aplicación de escritorio.
pub(crate) struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    /// `Cache-Control`, si hace falta.
    pub cache: Option<&'static str>,
    pub body: Vec<u8>,
}

/// Una petición a la aplicación: la API bajo `/api/` y, si no, la interfaz.
/// La seguridad del transporte (token, `Host`) la comprueba quien llama.
pub(crate) fn dispatch(app: &mut App, method: &str, path: &str, query: &str, body: &str) -> Reply {
    if !path.starts_with("/api/") {
        return asset(path);
    }
    match api(app, method, path, &query_params(query), body) {
        Ok((status, value)) => json_reply(status, &value),
        Err(error) => json_reply(500, &json!({"error": format!("{error:#}")})),
    }
}

pub fn serve(options: Options) -> Result<()> {
    let (dev, open_browser) = (options.dev, options.open_browser);
    let Bound { server, mut app, url } = bind(options, true)?;
    if dev && Assets::get("index.html").is_none() {
        println!("(sin ui/dist: la interfaz la sirve Vite)");
    }
    println!("Huella en {url}");
    println!("Ctrl+C para terminar.");
    if open_browser {
        crate::web::open_in_browser(&url);
    }
    run(&server, &mut app);
    Ok(())
}

/// Arranca la aplicación en un hilo, sin escribir nada (desde el servidor del
/// editor, la salida es el protocolo) ni indexar (ya lo hace él). Devuelve la
/// URL de entrada, con el token.
///
/// # Errors
/// Si no se puede abrir el puerto o la base de datos.
pub(crate) fn spawn(options: Options) -> Result<String> {
    let Bound { server, mut app, url } = bind(options, false)?;
    std::thread::spawn(move || run(&server, &mut app));
    Ok(url)
}

/// Servidor escuchando y su aplicación, aún sin atender peticiones.
struct Bound {
    server: Server,
    app: App,
    url: String,
}

fn bind(options: Options, index: bool) -> Result<Bound> {
    // El puerto pedido; si está ocupado (otra `huella ui` abierta), uno libre.
    let server = Server::http(("127.0.0.1", options.port))
        .or_else(|_| Server::http(("127.0.0.1", 0)))
        .map_err(|error| anyhow::anyhow!("no se pudo abrir el servidor local: {error}"))?;
    let port = server.server_addr().to_ip().context("dirección del servidor desconocida")?.port();
    let mut store = Store::open(&options.db).with_context(|| format!("abriendo {}", options.db.display()))?;
    if index {
        huella_engine::index(&mut store, &options.sources)?;
    }
    let token = crate::web::token("huella-ui");
    let mut allowed_hosts = vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let page_port = if options.dev {
        allowed_hosts.extend([format!("127.0.0.1:{VITE_PORT}"), format!("localhost:{VITE_PORT}")]);
        VITE_PORT
    } else {
        port
    };
    let url = format!("http://localhost:{page_port}/?t={token}");
    let mut app = App::new(store, options.db, options.sources, options.editor, options.model);
    app.token = token;
    app.allowed_hosts = allowed_hosts;
    Ok(Bound { server, app, url })
}

fn run(server: &Server, app: &mut App) {
    for request in server.incoming_requests() {
        if let Err(error) = handle(app, request) {
            eprintln!("aviso: {error:#}");
        }
    }
}

fn handle(app: &mut App, mut request: Request) -> Result<()> {
    let host = header(&request, "Host").unwrap_or_default();
    if !app.allowed_hosts.contains(&host) {
        return Ok(request.respond(Response::from_string("host no permitido").with_status_code(403))?);
    }
    let url = request.url().to_owned();
    let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    if path.starts_with("/api/") && header(&request, "X-Huella-Token").as_deref() != Some(app.token.as_str()) {
        let reply = json_reply(401, &json!({"error": "token no válido: abre la URL que imprime `huella ui`"}));
        return respond(request, reply);
    }
    let method = if *request.method() == Method::Post { "POST" } else { "GET" };
    let mut body = String::new();
    if method == "POST" {
        std::io::Read::read_to_string(request.as_reader(), &mut body)?;
    }
    let reply = dispatch(app, method, path, query, &body);
    respond(request, reply)
}

fn respond(request: Request, reply: Reply) -> Result<()> {
    let mut response =
        Response::from_data(reply.body).with_status_code(reply.status).with_header(content_type(reply.content_type));
    if let Some(cache) = reply.cache {
        response = response.with_header(raw_header("Cache-Control", cache));
    }
    Ok(request.respond(response)?)
}

fn api(app: &mut App, method: &str, path: &str, params: &HashMap<String, String>, body: &str) -> Result<(u16, Value)> {
    // Cada segmento se decodifica: una clave de tarea puede llevar «/» (`BUGFIX%2FPAGO-1`).
    let decoded: Vec<String> = path.trim_start_matches("/api/").split('/').map(path_segment).collect();
    let segments: Vec<&str> = decoded.iter().map(String::as_str).collect();
    let value = match (method, segments.as_slice()) {
        ("GET", ["overview"]) => overview(app)?,
        ("GET", ["search"]) => search(app, params)?,
        ("GET", ["decisions"]) => decisions(app, params)?,
        ("POST", ["decisions", uid, "status"]) => set_status(app, uid, body)?,
        ("POST", ["adr"]) => export_adr(app, body)?,
        ("GET", ["symbol"]) => symbol(app, params)?,
        ("GET", ["sessions"]) => sessions(app, params)?,
        ("GET", ["inbox"]) => inbox(app)?,
        ("GET", ["tasks"]) => tasks(app)?,
        ("GET", ["knowledge"]) => knowledge(app)?,
        ("POST", ["tasks"]) => create_task(app, body)?,
        ("GET", ["tasks", key]) => task_detail(app, key, params)?,
        ("POST", ["tasks", key, "target"]) => set_task_target(app, key, body)?,
        ("POST", ["tasks", key, "repos"]) => add_task_repo(app, key, body)?,
        ("POST", ["tasks", key, "repos", "remove"]) => remove_task_repo(app, key, body)?,
        // La tarea como cambios sin commitear en un worktree aparte, para el IDE.
        ("POST", ["tasks", key, "workspace"]) => {
            let prepared = huella_engine::workspace::prepare_task_workspace(&app.store, key)?;
            let repos: Vec<Value> = prepared
                .iter()
                .map(|found| json!({"repo": found.repo, "path": found.path, "files": found.files, "branch": found.branch, "base": found.base}))
                .collect();
            json!({"repos": repos})
        }
        ("POST", ["tasks", key, "workspace", "remove"]) => {
            json!({"removed": huella_engine::workspace::remove_task_workspace(&app.store, key)?.len()})
        }
        ("POST", ["tasks", key, "delete"]) => {
            forget_task_review(app, key);
            json!({"deleted": app.store.delete_task(key)?})
        }
        ("POST", ["review", session, "refresh"]) => {
            // Se vuelve a traer el remoto y a construir la revisión al pedirla.
            if app.review.as_ref().is_some_and(|(review, _)| review.session_id.starts_with(session)) {
                app.review = None;
            }
            json!({})
        }
        ("GET", ["branch"]) => branch(app, params)?,
        ("GET", ["review", session]) => review(app, session)?,
        ("POST", ["review", session, "mark"]) => mark(app, session, body)?,
        ("POST", ["review", session, "status"]) => set_status_of_review(app, session, body)?,
        ("POST", ["review", session, "comments"]) => add_comment(app, session, body)?,
        ("GET", ["review", session, "feedback"]) => feedback(app, session)?,
        ("GET", ["review", session, "impact"]) => impact(app, session)?,
        ("GET", ["review", session, "definition"]) => definition(app, session, params)?,
        ("GET", ["review", session, "context"]) => prior_context(app, session, params)?,
        ("GET", ["review", session, "revisions"]) => revisions(app, session)?,
        ("POST", ["review", session, "changes"]) => changes_since(app, session, body)?,
        ("POST", ["review", session, "coverage"]) => return start_coverage(app, session),
        ("POST", ["review", session, "guide"]) => return start_guide(app, session, body),
        ("POST", ["review", session, "storyline"]) => return start_storyline(app, session),
        ("POST", ["review", session, "audit"]) => return start_audit(app, session),
        ("POST", ["review", session, "walkthrough"]) => return start_walkthrough(app, session, body),
        ("POST", ["review", session, "learning"]) => record_check(app, session, body)?,
        ("POST", ["review", session, "understanding"]) => set_understanding(app, session, body)?,
        ("POST", ["review", session, "explanation"]) => save_explanation(app, session, body)?,
        ("POST", ["review", session, "time"]) => add_time(app, session, body)?,
        ("POST", ["review", session, "guide", "check"]) => check_guide(app, session, body)?,
        ("POST", ["review", session, "ask"]) => return ask(app, session, body),
        ("POST", ["review", session, "ask", "clear"]) => clear_questions(app, session, body)?,
        ("POST", ["comments", id]) => update_comment(app, id, body)?,
        ("POST", ["code", "ask"]) => return ask_code(app, body),
        ("GET", ["code", "questions"]) => code_questions(app, params)?,
        ("GET", ["code", "file"]) => code_file(params)?,
        ("POST", ["code", "ask", "dismiss"]) => dismiss_code_ask(app, body)?,
        ("POST", ["code", "explain"]) => return explain_code(app, body),
        ("POST", ["symbol", "understand"]) => return understand_symbol(app, body),
        ("GET", ["symbol", "guide"]) => symbol_guide(app, params)?,
        ("GET", ["code", "explanations"]) => code_explanations(app, params)?,
        ("POST", ["code", "explain", "dismiss"]) => dismiss_explain(app, body)?,
        ("POST", ["code", "explanations", id, "delete"]) => {
            let id: i64 = id.parse().context("id no válido")?;
            json!({"deleted": app.store.delete_code_explanation(id)?})
        }
        ("POST", ["code", "questions", id, "delete"]) => {
            json!({"deleted": app.store.delete_code_question(id.parse().context("id no válido")?)?})
        }
        ("GET", ["status"]) => status(app)?,
        ("GET", ["settings"]) => crate::settings::view(&app.model, &app.probing),
        ("POST", ["settings"]) => {
            crate::settings::save(body)?;
            crate::settings::view(&app.model, &app.probing)
        }
        ("POST", ["settings", "key"]) => {
            crate::settings::save_key(body)?;
            crate::settings::view(&app.model, &app.probing)
        }
        ("POST", ["settings", "test"]) => {
            crate::settings::probe(&app.model, &app.probing);
            crate::settings::view(&app.model, &app.probing)
        }
        ("GET", ["jobs"]) => json!({"jobs": *app.jobs.lock().unwrap_or_else(PoisonError::into_inner)}),
        ("POST", ["jobs", kind]) => return Ok(start_job(app, kind)),
        ("POST", ["open"]) => open(app, body)?,
        _ => return Ok((404, json!({"error": "no encontrado"}))),
    };
    Ok((200, value))
}

fn overview(app: &App) -> Result<Value> {
    let stats = app.store.stats()?;
    let decisions = app.store.decisions(&DecisionFilter::default())?.len();
    let sessions = huella_engine::list_sessions(&app.store, 200)?;
    let mut projects: BTreeSet<String> = app.store.decision_projects()?.into_iter().collect();
    projects.extend(sessions.iter().filter_map(|s| s.project.clone()));
    Ok(json!({
        "stats": {
            "sessions": stats.sessions,
            "edits": stats.edits,
            "symbols": stats.anchored_symbols,
            "transcripts": stats.transcripts,
            "decisions": decisions,
        },
        "projects": projects,
        "recent": sessions.iter().take(6).map(session_json).collect::<Vec<_>>(),
        "editor": editor_name(app.editor),
        "semantic": crate::embedder(None, None).map(|e| huella_decisions::Embedder::model_id(&e)),
        "extractor": extractor_label(&app.model),
    }))
}

fn search(app: &App, params: &HashMap<String, String>) -> Result<Value> {
    let text = params.get("q").cloned().unwrap_or_default();
    let query = SearchQuery {
        text,
        project: non_empty(params.get("project")),
        limit: SEARCH_LIMIT,
        include_inactive: params.get("all").is_some_and(|v| v == "1"),
    };
    let embedder = params.get("semantic").is_some_and(|v| v == "1").then(|| crate::embedder(None, None)).flatten();
    let (hits, warning) = huella_engine::embeddings::search(
        &app.store,
        &query,
        embedder.as_ref().map(|e| e as &dyn huella_decisions::Embedder),
    )?;
    let mut projects: HashMap<String, Option<String>> = HashMap::new();
    let mut out = Vec::new();
    for hit in &hits {
        out.push(match hit {
            SearchHit::Request { session_id, at, prompt, snippet, paths, symbols, edits, score, found_by } => {
                if !projects.contains_key(session_id) {
                    projects.insert(session_id.clone(), huella_engine::session_project(&app.store, session_id)?);
                }
                json!({
                    "kind": "request",
                    "key": format!("{session_id}:{}", prompt.as_deref().unwrap_or_default()),
                    "session_id": session_id,
                    "project": projects[session_id],
                    "at": at,
                    "prompt": prompt,
                    "snippet": snippet,
                    "paths": paths,
                    "symbols": symbols.iter().map(|s| json!({"path": s.path, "name": s.name})).collect::<Vec<_>>(),
                    "edits": edits,
                    "score": score,
                    "found_by": found_by_name(*found_by),
                })
            }
            SearchHit::Decision { decision, snippet, score, found_by } => json!({
                "kind": "decision",
                "key": decision.uid,
                "decision": decision_json(decision),
                "snippet": snippet,
                "score": score,
                "found_by": found_by_name(*found_by),
            }),
        });
    }
    Ok(json!({"hits": out, "warning": warning, "semantic": embedder.is_some()}))
}

fn decisions(app: &App, params: &HashMap<String, String>) -> Result<Value> {
    let project = non_empty(params.get("project"));
    let filter = DecisionFilter { project: project.clone(), include_inactive: true, ..DecisionFilter::default() };
    let all = app.store.decisions(&filter)?;
    let scope = params.get("scope").map_or("project", String::as_str);
    let status = params.get("status").map_or("active", String::as_str);
    let mut counts: BTreeMap<&str, usize> = [("project", 0), ("user", 0), ("path", 0)].into_iter().collect();
    for decision in all.iter().filter(|d| d.status == "accepted") {
        *counts.entry(scope_of(decision)).or_default() += 1;
    }
    let listed: Vec<Value> = all
        .iter()
        .filter(|d| scope_of(d) == scope)
        .filter(|d| match status {
            "active" => d.status == "accepted",
            "superseded" => d.status == "superseded",
            "inactive" => matches!(d.status.as_str(), "rejected" | "proposed"),
            _ => true,
        })
        .map(decision_json)
        .collect();
    Ok(json!({"decisions": listed, "counts": counts, "project": project}))
}

fn set_status(app: &App, uid: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let status = request["status"].as_str().unwrap_or_default();
    if !matches!(status, "accepted" | "rejected" | "superseded" | "proposed" | "auto") {
        bail!("estado desconocido: {status}");
    }
    let found = app.store.decisions_by_uid(uid)?;
    let [decision] = found.as_slice() else { bail!("no hay una única decisión con el id {uid}") };
    app.store.set_decision_status(&decision.uid, (status != "auto").then_some(status))?;
    let updated = app.store.decisions_by_uid(&decision.uid)?;
    Ok(json!({"decision": updated.first().map(decision_json)}))
}

fn export_adr(app: &App, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let project = request["project"].as_str().filter(|p| p.starts_with('/')).context("falta el proyecto")?;
    let out = Path::new(project).join("docs").join("adr");
    let report = huella_engine::adr::export_adrs(&app.store, project, &out, false)?;
    let show = |paths: &[PathBuf]| paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>();
    Ok(json!({
        "out": out.display().to_string(),
        "written": show(&report.written),
        "unchanged": report.unchanged,
        "edited_by_hand": show(&report.edited_by_hand),
        "orphaned": show(&report.orphaned),
    }))
}

fn symbol(app: &App, params: &HashMap<String, String>) -> Result<Value> {
    let path = params.get("path").filter(|p| p.starts_with('/')).context("falta la ruta absoluta del fichero")?;
    let source = std::fs::read_to_string(path).with_context(|| format!("{path} ya no existe o no se puede leer"))?;
    let memory = if let Some(name) = params.get("name") {
        huella_engine::memory_of(&app.store, Path::new(path), &source, name, &read_from_disk)?
    } else {
        let line = params.get("line").and_then(|l| l.parse().ok()).unwrap_or(1);
        huella_engine::memory_at(&app.store, Path::new(path), &source, line)?
    };
    let key = huella_engine::normalize_path(Path::new(path), None);
    let filter = DecisionFilter { scope: Some("path".into()), ..DecisionFilter::default() };
    let applying: Vec<Value> = app
        .store
        .decisions(&filter)?
        .iter()
        .filter(|d| d.scope_path.as_deref().is_some_and(|scope| key.starts_with(scope)))
        .map(decision_json)
        .collect();
    let memory = memory.map(|memory| {
        json!({
            "symbol": memory.symbol,
            "changed": memory.changed_since_last_session,
            "entries": memory.entries.iter().map(entry_json).collect::<Vec<_>>(),
            "origins": memory.origins.iter().map(|o| json!({
                "path": o.path,
                "name": o.qualified_name,
                "link": match o.link { Link::Renamed => "renamed", Link::Moved => "moved", Link::MovedAndRenamed => "moved_and_renamed" },
                "similarity": o.similarity,
            })).collect::<Vec<_>>(),
        })
    });
    Ok(json!({"path": path, "memory": memory, "decisions": applying}))
}

/// Revisión de la rama actual de un proyecto contra su base.
fn branch(app: &App, params: &HashMap<String, String>) -> Result<Value> {
    let project = non_empty(params.get("project")).context("indica el proyecto")?;
    let base = non_empty(params.get("base"));
    let review = huella_engine::branch::branch_review(&app.sources, Path::new(&project), base.as_deref())?;
    Ok(serde_json::to_value(review)?)
}

fn sessions(app: &App, params: &HashMap<String, String>) -> Result<Value> {
    let limit = params.get("limit").and_then(|l| l.parse().ok()).unwrap_or(50);
    let listed = huella_engine::list_sessions(&app.store, limit)?;
    Ok(json!({"sessions": listed.iter().map(session_json).collect::<Vec<_>>()}))
}

/// Cuánto de cada nivel del triaje tiene ya veredicto.
#[derive(Debug, Default, Serialize)]
struct Comprehension {
    must: Tally,
    acknowledge: Tally,
    skip: Tally,
}

#[derive(Debug, Default, Serialize)]
struct Tally {
    total: usize,
    done: usize,
}

impl Comprehension {
    fn count(&mut self, level: Level, done: bool) {
        let tally = match level {
            Level::Must => &mut self.must,
            Level::Acknowledge => &mut self.acknowledge,
            Level::Skip => &mut self.skip,
        };
        tally.total += 1;
        tally.done += usize::from(done);
    }
}

fn review(app: &mut App, session: &str) -> Result<Value> {
    load_review(app, session)?;
    let (review, plan) = app.review.as_ref().context("revisión no cargada")?;
    let points = huella_review::attention::attention(review, plan);
    let narrations = huella_engine::narration::narrations(&app.store, review, plan, &points)?;
    let mut value = crate::web::payload(review, plan, &app.store.review_marks(&review.session_id)?, app.editor);
    value["narrations"] = serde_json::to_value(&narrations)?;
    let project = review_project(app, &review.session_id)?;
    value["project"] = json!(project);
    let Assessment { coverage, evidence, policy, policy_error, triage } =
        assess(&app.store, review, plan, &points, &app.activity, project.as_deref())?;
    let mut declared = huella_engine::declared::for_steps(&app.store, review, plan)?;
    let story = task_story(app, review, plan, &triage, &declared)?;
    let context: Vec<huella_engine::guide::StepContext<'_>> = (0..plan.len())
        .map(|index| huella_engine::guide::StepContext {
            evidence: &evidence[index],
            triage: &triage[index],
            declared: declared.get(&index).map_or(&[], Vec::as_slice),
            story: story.as_ref().and_then(|story| huella_engine::guide::story_of(story, index)),
        })
        .collect();
    let mut guides = huella_engine::guide::guides(&app.store, review, plan, &context)?;
    drop(context);
    // En una tarea: lo que pide, cómo está cada repositorio, el repositorio de cada paso y el guion.
    add_task(app, review, plan, story.as_ref(), &mut value)?;
    if let Some(story) = &story {
        add_audit(app, review, plan, story, &triage, &declared, &mut value)?;
    }
    // Lo que contó el agente manda sobre lo que preparó el modelo revisor.
    let walkthrough = match huella_engine::walkthrough::declared(&app.store, review, plan)? {
        Some(told) => Some(told),
        None => huella_engine::walkthrough::stored(&app.store, review, plan)?,
    };
    value["walkthrough"] = json!(walkthrough);
    value["default_view"] = json!(crate::config::get().review.view);
    value["learning"] = learning(app, &review.session_id)?;
    value["walking"] = json!(app.walking.lock().unwrap_or_else(PoisonError::into_inner).get(&review.session_id));
    // Veredicto de cada paso, si se dio con su contenido actual.
    let verdicts = app.store.review_verdicts(&review.session_id)?;
    // Lo que se dijo entender de cada paso, si fue con su contenido actual.
    let understood = app.store.understandings(&review.session_id)?;
    let known = known_classes(app, &review.session_id)?;
    let mut comprehension = Comprehension::default();
    if let Some(steps) = value["steps"].as_array_mut() {
        for (index, (((step, flow), found), triaged)) in
            steps.iter_mut().zip(plan).zip(evidence).zip(&triage).enumerate()
        {
            let verdict = verdicts
                .get(&flow.key(review))
                .filter(|v| v.content_hash == flow.content_hash())
                .map(|v| v.verdict.as_str());
            comprehension.count(triaged.level, verdict.is_some());
            step["verdict"] = json!(verdict);
            step["understanding"] = json!(understood_now(&understood, review, flow));
            step["known"] = known_of(&known, review, flow);
            step["evidence"] = serde_json::to_value(found)?;
            step["triage"] = serde_json::to_value(triaged)?;
            step["guide"] = serde_json::to_value(guides.remove(&index))?;
            step["declared"] = serde_json::to_value(declared.remove(&index).unwrap_or_default())?;
        }
    }
    value["teach_back"] = teach_back(app, &review.session_id, policy.teach_back, &triage)?;
    value["times"] = json!(app.store.review_times(&review.session_id)?);
    value["policy"] = json!({
        "preset": policy.preset, "source": policy.source, "levels": policy.levels, "default": policy.default,
        "checkpoints": policy.checkpoints, "error": policy_error,
    });
    value["guiding"] = json!(app.guiding.lock().unwrap_or_else(PoisonError::into_inner).get(&review.session_id));
    value["comprehension"] = serde_json::to_value(comprehension)?;
    app.store.record_review_steps(&review.session_id, plan.len())?;
    let states = app.store.review_states()?;
    value["status"] = json!(states.get(&review.session_id).map_or("pending", |s| s.status.as_str()));
    value["comments"] = json!(app.store.comments(&review.session_id)?.iter().map(comment_json).collect::<Vec<_>>());
    value["questions"] = json!(app.store.questions(&review.session_id)?.iter().map(|q| json!({
        "id": q.id, "step_key": q.step_key, "question": q.question, "answer": q.answer, "model": q.model, "created_at": q.created_at,
    })).collect::<Vec<_>>());
    value["asking"] = json!(
        app.asking.lock().unwrap_or_else(PoisonError::into_inner).get(&review.session_id).cloned().unwrap_or_default()
    );
    // Lo que se preguntó sobre líneas de esta revisión: se avisa aunque se esté en otra página.
    let code_asking: Vec<PendingCodeAsk> = app
        .code_asking
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|pending| review.files.iter().any(|file| file.path == pending.path))
        .cloned()
        .collect();
    value["code_asking"] = json!(code_asking);
    add_follow_ups(app, review, &mut value)?;
    value["ask_model"] = json!(extractor_label(&app.model));
    value["ask_problem"] = json!(crate::model_problem(&app.model));
    value["ask_thinking"] = crate::settings::thinking_option(&app.model);
    value["coverage"] = serde_json::to_value(coverage)?;
    value["covering"] = match app.covering.lock().unwrap_or_else(PoisonError::into_inner).get(&review.session_id) {
        Some(None) => json!({"running": true}),
        Some(Some(error)) => json!({"running": false, "error": error}),
        None => Value::Null,
    };
    Ok(value)
}

/// La bandeja: sesiones recientes con su estado de revisión.
pub(crate) fn inbox(app: &App) -> Result<Value> {
    let states = app.store.review_states()?;
    let sessions = huella_engine::list_sessions(&app.store, 100)?;
    let items: Vec<Value> = sessions
        .iter()
        .map(|listing| {
            let state = states.get(&listing.summary.id);
            let mut item = session_json(listing);
            item["status"] = json!(state.map_or("pending", |s| s.status.as_str()));
            item["steps"] = json!(state.and_then(|s| s.steps));
            item["reviewed"] = json!(state.map_or(0, |s| s.reviewed));
            item["open_comments"] = json!(state.map_or(0, |s| s.open_comments));
            item["status_at"] = json!(state.map(|s| s.updated_at.clone()));
            item
        })
        .collect();
    Ok(json!({"sessions": items}))
}

fn comment_json(comment: &huella_store::ReviewComment) -> Value {
    json!({
        "id": comment.id,
        "step_key": comment.step_key,
        "path": comment.path,
        "symbol": comment.symbol,
        "quote": comment.quote,
        "body": comment.body,
        "status": comment.status,
        "created_at": comment.created_at,
        "resolved_at": comment.resolved_at,
        "resolution": comment.resolution,
    })
}

/// Pasa la sesión a «en revisión» la primera vez que se marca o comenta algo.
fn start_reviewing(app: &App, session_id: &str, steps: usize) -> Result<()> {
    if app.store.review_status(session_id)?.is_none() {
        app.store.set_review_status(session_id, Some("in_review"), Some(steps))?;
    }
    Ok(())
}

fn set_status_of_review(app: &mut App, session: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let status = request["status"].as_str().unwrap_or_default();
    if !matches!(status, "pending" | "in_review" | "changes_requested" | "approved") {
        bail!("estado desconocido: {status}");
    }
    load_review(app, session)?;
    let (session_id, steps) = app
        .review
        .as_ref()
        .map(|(review, plan)| (review.session_id.clone(), plan.len()))
        .context("revisión no cargada")?;
    app.store.set_review_status(&session_id, (status != "pending").then_some(status), Some(steps))?;
    Ok(json!({"status": status}))
}

fn add_comment(app: &mut App, session: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let key = request["key"].as_str().context("falta key")?;
    let text = request["body"].as_str().map(str::trim).filter(|t| !t.is_empty()).context("el comentario está vacío")?;
    load_review(app, session)?;
    let (review, plan) = app.review.as_ref().context("revisión no cargada")?;
    let step = plan.iter().find(|step| step.key(review) == key).context("ese paso ya no existe")?;
    let comment = huella_store::NewComment {
        session_id: &review.session_id,
        step_key: key,
        path: &review.files[step.file].path,
        symbol: step.symbol.as_ref().map(|s| s.qualified_name.as_str()),
        quote: request["quote"].as_str().filter(|q| !q.trim().is_empty()),
        body: text,
    };
    let id = app.store.add_comment(&comment)?;
    start_reviewing(app, &review.session_id, plan.len())?;
    Ok(json!({"id": id}))
}

fn update_comment(app: &App, id: &str, body: &str) -> Result<Value> {
    let id: i64 = id.parse().context("id de comentario no válido")?;
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let found = match request["status"].as_str() {
        Some("deleted") => app.store.delete_comment(id)?,
        Some(status @ ("open" | "resolved" | "dismissed")) => {
            app.store.set_comment_status(id, status, request["resolution"].as_str())?
        }
        other => bail!("estado desconocido: {other:?}"),
    };
    if !found {
        bail!("no hay ningún comentario {id}");
    }
    Ok(json!({}))
}

fn repo_json(state: &huella_engine::task::RepoSync) -> Value {
    let mut value = serde_json::to_value(state).unwrap_or_default();
    value["name"] = json!(Path::new(&state.repo).file_name().map(|name| name.to_string_lossy().into_owned()));
    value["warnings"] = json!(state.warnings());
    value
}

/// Tareas con su estado de revisión.
fn tasks(app: &App) -> Result<Value> {
    let states = app.store.review_states()?;
    let tasks = app
        .store
        .tasks()?
        .into_iter()
        .map(|task| {
            let repos = app.store.task_repos(&task.key)?;
            let review_id = huella_engine::task::review_id(&task.key);
            let state = states.get(&review_id);
            let branches: Vec<(String, String)> =
                repos.iter().map(|repo| (repo.repo.clone(), repo.branch.clone())).collect();
            // Si falla git, la tarea sale igual: solo sin el aviso.
            let advanced = huella_engine::revisions::advanced(&app.store, &review_id, &branches).unwrap_or(false);
            Ok(json!({
                "key": task.key,
                "title": task.title,
                "description": task.description,
                "branch": task.branch,
                "updated_at": task.updated_at,
                "repos": repos.iter().map(|repo| json!({
                    "repo": repo.repo,
                    "name": Path::new(&repo.repo).file_name().map(|name| name.to_string_lossy().into_owned()),
                    "branch": repo.branch,
                    "target": repo.target,
                })).collect::<Vec<_>>(),
                "status": state.map_or("pending", |state| state.status.as_str()),
                "steps": state.and_then(|state| state.steps),
                "reviewed": state.map_or(0, |state| state.reviewed),
                "advanced": advanced,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"tasks": tasks}))
}

/// Crea la tarea (o cambia su descripción) y busca sus ramas.
fn create_task(app: &mut App, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let key = request["key"].as_str().map(str::trim).filter(|key| !key.is_empty()).context("falta la clave")?;
    let key = key.to_ascii_uppercase();
    let title = request["title"].as_str().map(str::trim).filter(|title| !title.is_empty());
    let description = request["description"].as_str().unwrap_or_default();
    app.store.save_task(&key, title, description)?;
    if let Some(branch) = request["branch"].as_str().map(str::trim).filter(|branch| !branch.is_empty()) {
        app.store.set_task_branch(&key, Some(branch))?;
    }
    let extra: Vec<PathBuf> = request["repos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|repo| repo.as_str().map(str::trim).filter(|repo| !repo.is_empty()).map(PathBuf::from))
        .collect();
    let added = huella_engine::task::discover(&app.store, &key, &extra)?;
    Ok(json!({"key": key, "added": added.len()}))
}

/// Repositorios de la tarea, cómo están y destinos probables de los que no tienen.
fn task_detail(app: &App, key: &str, params: &HashMap<String, String>) -> Result<Value> {
    let task = app.store.task(key)?.with_context(|| format!("no hay ninguna tarea {key}"))?;
    let fetch = params.get("fetch").is_some_and(|value| value == "1");
    let repos = app.store.task_repos(key)?;
    let preferred = repos.iter().find_map(|repo| repo.target.clone());
    let repos: Vec<Value> = repos
        .iter()
        .map(|repo| {
            let state = huella_engine::task::sync(Path::new(&repo.repo), &repo.branch, repo.target.as_deref(), fetch);
            let mut value = repo_json(&state);
            value["candidates"] = json!(
                huella_engine::task::suggest_targets(Path::new(&repo.repo), &repo.branch, preferred.as_deref())
                    .unwrap_or_default()
            );
            value
        })
        .collect();
    Ok(json!({
        "key": task.key,
        "title": task.title,
        "description": task.description,
        "branch": task.branch,
        "review": huella_engine::task::review_id(key),
        "repos": repos,
    }))
}

/// Fija el destino de un repositorio de la tarea, o de todos.
fn set_task_target(app: &mut App, key: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let target =
        request["target"].as_str().map(str::trim).filter(|target| !target.is_empty()).context("falta el destino")?;
    let only = request["repo"].as_str();
    let mut changed = 0;
    for repo in app.store.task_repos(key)? {
        if only.is_none_or(|only| only == repo.repo) {
            app.store.set_task_repo(key, &huella_store::TaskRepo { target: Some(target.to_owned()), ..repo })?;
            changed += 1;
        }
    }
    forget_task_review(app, key);
    Ok(json!({"changed": changed}))
}

/// Añade a la tarea un repositorio con su rama (por defecto, la de la copia de trabajo).
fn add_task_repo(app: &mut App, key: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let dir = request["repo"].as_str().map(str::trim).filter(|dir| !dir.is_empty()).context("falta el repositorio")?;
    let root =
        huella_engine::task::repo_root(Path::new(dir)).with_context(|| format!("{dir} no es un repositorio de git"))?;
    let branch = match request["branch"].as_str().map(str::trim).filter(|branch| !branch.is_empty()) {
        Some(branch) => branch.to_owned(),
        None => huella_engine::task::checked_out(&root).context("indica la rama")?,
    };
    let target = request["target"].as_str().map(str::trim).filter(|target| !target.is_empty()).map(str::to_owned);
    app.store.set_task_repo(key, &huella_store::TaskRepo { repo: root.display().to_string(), branch, target })?;
    forget_task_review(app, key);
    Ok(json!({}))
}

fn remove_task_repo(app: &mut App, key: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let repo = request["repo"].as_str().context("falta el repositorio")?;
    let removed = app.store.remove_task_repo(key, repo)?;
    forget_task_review(app, key);
    Ok(json!({"removed": removed}))
}

/// Tras cambiar los repositorios o los destinos, la revisión se rehace.
fn forget_task_review(app: &mut App, key: &str) {
    let id = huella_engine::task::review_id(key);
    if app.review.as_ref().is_some_and(|(review, _)| review.session_id == id) {
        app.review = None;
    }
}

/// Cobertura de la petición de cada turno: la calcula un hilo con el modelo
/// configurado; la revisión la muestra en curso mientras tanto.
fn start_coverage(app: &mut App, session: &str) -> Result<(u16, Value)> {
    if let Some(problem) = crate::model_problem(&app.model) {
        bail!(problem);
    }
    load_review(app, session)?;
    let (review, plan) = app.review.clone().context("revisión no cargada")?;
    let session_id = review.session_id.clone();
    {
        let mut running = app.covering.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(running.get(&session_id), Some(None)) {
            return Ok((202, json!({"running": true})));
        }
        running.insert(session_id.clone(), None);
    }
    let (covering, db, model) = (Arc::clone(&app.covering), app.db.clone(), app.model.clone());
    std::thread::spawn(move || {
        let outcome = (|| -> Result<Vec<String>> {
            let store = Store::open(&db)?;
            let model = crate::build_model(&model)?;
            let points = huella_review::attention::attention(&review, &plan);
            Ok(huella_engine::coverage::cover(&store, &review, &plan, &points, model.as_ref(), |_| {})?.failures)
        })();
        let mut all = covering.lock().unwrap_or_else(PoisonError::into_inner);
        match outcome {
            Ok(failures) if failures.is_empty() => {
                all.remove(&session_id);
            }
            Ok(failures) => {
                all.insert(session_id, Some(failures.join("; ")));
            }
            Err(error) => {
                all.insert(session_id, Some(format!("{error:#}")));
            }
        }
    });
    Ok((202, json!({"running": true})))
}

/// Guía de los pasos pedidos (`keys`): un hilo los recorre en orden con el
/// modelo configurado. Si ya hay uno con esta sesión, los nuevos se añaden a
/// su cola.
fn start_guide(app: &mut App, session: &str, body: &str) -> Result<(u16, Value)> {
    if let Some(problem) = crate::model_problem(&app.model) {
        bail!(problem);
    }
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let keys: Vec<String> = request["keys"]
        .as_array()
        .context("falta keys")?
        .iter()
        .filter_map(|key| key.as_str().map(str::to_owned))
        .collect();
    load_review(app, session)?;
    let (review, plan) = app.review.clone().context("revisión no cargada")?;
    let session_id = review.session_id.clone();
    let project = review_project(app, &session_id)?;
    let points = huella_review::attention::attention(&review, &plan);
    let Assessment { evidence, triage, .. } =
        assess(&app.store, &review, &plan, &points, &app.activity, project.as_deref())?;
    let declared = huella_engine::declared::for_steps(&app.store, &review, &plan)?;
    let told = task_story(app, &review, &plan, &triage, &declared)?;
    let wanted: Vec<String> = plan
        .iter()
        .zip(&triage)
        .map(|(flow, triaged)| (flow.key(&review), triaged))
        .filter(|(key, triaged)| keys.contains(key) && huella_engine::guide::wanted(triaged))
        .map(|(key, _)| key)
        .collect();
    {
        let mut all = app.guiding.lock().unwrap_or_else(PoisonError::into_inner);
        let running = all.get(&session_id).is_some_and(|guiding| !guiding.pending.is_empty());
        let guiding = all.entry(session_id.clone()).or_default();
        if !running {
            guiding.errors.clear();
        }
        for key in wanted {
            if !guiding.pending.contains(&key) {
                guiding.pending.push(key);
            }
        }
        if running || guiding.pending.is_empty() {
            return Ok((202, json!(guiding)));
        }
    }
    let (guiding, db, model) = (Arc::clone(&app.guiding), app.db.clone(), app.model.clone());
    std::thread::spawn(move || {
        let setup =
            Store::open(&db).map_err(anyhow::Error::from).and_then(|store| Ok((store, crate::build_model(&model)?)));
        loop {
            let Some(key) = guiding
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&session_id)
                .and_then(|guiding| guiding.pending.first().cloned())
            else {
                break;
            };
            let outcome = match &setup {
                Ok((store, llm)) => plan
                    .iter()
                    .position(|flow| flow.key(&review) == key)
                    .context("el paso ya no está en la revisión")
                    .and_then(|index| {
                        let context = huella_engine::guide::StepContext {
                            evidence: &evidence[index],
                            triage: &triage[index],
                            declared: declared.get(&index).map_or(&[], Vec::as_slice),
                            story: told.as_ref().and_then(|told| huella_engine::guide::story_of(told, index)),
                        };
                        huella_engine::guide::guide_step(store, &review, &plan, index, context, llm.as_ref())
                            .map_err(anyhow::Error::from)
                    }),
                Err(error) => Err(anyhow::anyhow!("{error:#}")),
            };
            let mut all = guiding.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(state) = all.get_mut(&session_id) else { break };
            state.pending.retain(|pending| *pending != key);
            if let Err(error) = outcome {
                state.errors.push(format!("{key}: {error:#}"));
            }
        }
    });
    Ok((202, json!({"running": true})))
}

/// Lo que la revisión de una tarea lleva además de la de una sesión. No hace
/// nada si la revisión es de una sesión.
fn add_task(
    app: &App,
    review: &SessionReview,
    plan: &[FlowStep],
    story: Option<&huella_engine::storyline::Storyline>,
    value: &mut Value,
) -> Result<()> {
    let (Some(key), Some(repos)) = (review.session_id.strip_prefix("task:"), &app.task_repos) else {
        return Ok(());
    };
    let task = app.store.task(key)?;
    value["task"] = json!({
        "key": key,
        "title": task.as_ref().and_then(|task| task.title.clone()),
        "description": task.as_ref().map(|task| task.description.clone()).unwrap_or_default(),
        "repos": repos.iter().map(repo_json).collect::<Vec<_>>(),
    });
    if let Some(steps) = value["steps"].as_array_mut() {
        for (step, flow) in steps.iter_mut().zip(plan) {
            step["repo"] = json!(repo_of(repos, &review.files[flow.file].path).map(|repo| &repo.repo));
        }
    }
    value["storyline"] = serde_json::to_value(story)?;
    value["storylining"] =
        json!(app.storylining.lock().unwrap_or_else(PoisonError::into_inner).get(&review.session_id));
    Ok(())
}

/// El guion de una tarea: el que contó el agente; si no, el del modelo revisor; si
/// no, el automático. `None` si la revisión es de una sesión.
fn task_story(
    app: &App,
    review: &SessionReview,
    plan: &[FlowStep],
    triage: &[huella_engine::triage::StepTriage],
    declared: &BTreeMap<usize, Vec<huella_engine::declared::DeclaredView>>,
) -> Result<Option<huella_engine::storyline::Storyline>> {
    let (Some(key), Some(repos)) = (review.session_id.strip_prefix("task:"), &app.task_repos) else {
        return Ok(None);
    };
    let task = app.store.task(key)?;
    let refs: Vec<huella_engine::storyline::RepoRef> =
        repos.iter().map(|repo| huella_engine::storyline::RepoRef::new(&repo.repo)).collect();
    let with_branch: Vec<(huella_engine::storyline::RepoRef, String)> =
        refs.iter().cloned().zip(repos.iter().map(|repo| repo.branch.clone())).collect();
    let input = huella_engine::storyline::StoryInput {
        title: task.as_ref().and_then(|task| task.title.as_deref()),
        description: task.as_ref().map_or("", |task| task.description.as_str()),
        repos: &refs,
        triage,
        declared,
    };
    let story = match huella_engine::storyline::declared(&app.store, review, plan, &with_branch)? {
        Some(story) => story,
        None => match huella_engine::storyline::storyline(&app.store, review, plan, input)? {
            Some(story) => story,
            None => huella_engine::storyline::fallback(review, plan, &refs),
        },
    };
    Ok(Some(story))
}

/// Lo que sabe el guion de la tarea para responder una pregunta: el paso en su
/// capítulo o, sin paso, el cambio entero. `None` si no es una tarea.
fn ask_background(app: &App, review: &SessionReview, plan: &[FlowStep], step: Option<usize>) -> Result<Option<String>> {
    if !review.session_id.starts_with("task:") {
        return Ok(None);
    }
    let project = review_project(app, &review.session_id)?;
    let points = huella_review::attention::attention(review, plan);
    let Assessment { triage, .. } = assess(&app.store, review, plan, &points, &app.activity, project.as_deref())?;
    let declared = huella_engine::declared::for_steps(&app.store, review, plan)?;
    let Some(story) = task_story(app, review, plan, &triage, &declared)? else { return Ok(None) };
    let place = step.and_then(|step| huella_engine::guide::story_of(&story, step));
    Ok(Some(place.map_or_else(
        || huella_engine::guide::render_overview(&story),
        |place| huella_engine::guide::render_story(review, plan, &place),
    )))
}

/// El título y lo que pide una tarea, y sus repositorios.
type TaskInput = (Option<String>, String, Vec<huella_engine::storyline::RepoRef>);

/// Lo que se le cuenta al modelo de una tarea: su título y lo que pide, y sus repositorios.
fn task_input_parts(app: &App, review: &SessionReview) -> Result<Option<TaskInput>> {
    let (Some(key), Some(repos)) = (review.session_id.strip_prefix("task:"), &app.task_repos) else {
        return Ok(None);
    };
    let task = app.store.task(key)?;
    let refs = repos.iter().map(|repo| huella_engine::storyline::RepoRef::new(&repo.repo)).collect();
    Ok(Some((
        task.as_ref().and_then(|task| task.title.clone()),
        task.map(|task| task.description).unwrap_or_default(),
        refs,
    )))
}

/// El último contraste del guion con el código, y si hay uno en curso.
fn add_audit(
    app: &App,
    review: &SessionReview,
    plan: &[FlowStep],
    story: &huella_engine::storyline::Storyline,
    triage: &[huella_engine::triage::StepTriage],
    declared: &BTreeMap<usize, Vec<huella_engine::declared::DeclaredView>>,
    value: &mut Value,
) -> Result<()> {
    let Some((title, description, refs)) = task_input_parts(app, review)? else { return Ok(()) };
    let input = huella_engine::storyline::StoryInput {
        title: title.as_deref(),
        description: &description,
        repos: &refs,
        triage,
        declared,
    };
    let context_tokens = crate::config::get().llm.context_tokens;
    value["audit"] = json!(huella_engine::audit::stored(&app.store, review, plan, input, story, context_tokens)?);
    value["auditing"] = json!(app.auditing.lock().unwrap_or_else(PoisonError::into_inner).get(&review.session_id));
    Ok(())
}

/// Contrasta el guion de la tarea con su código en otro hilo: puede tardar.
fn start_audit(app: &mut App, session: &str) -> Result<(u16, Value)> {
    if let Some(problem) = crate::model_problem(&app.model) {
        bail!(problem);
    }
    load_review(app, session)?;
    let (review, plan) = app.review.clone().context("revisión no cargada")?;
    let project = review_project(app, &review.session_id)?;
    let points = huella_review::attention::attention(&review, &plan);
    let Assessment { triage, .. } = assess(&app.store, &review, &plan, &points, &app.activity, project.as_deref())?;
    let declared = huella_engine::declared::for_steps(&app.store, &review, &plan)?;
    let told = task_story(app, &review, &plan, &triage, &declared)?.context("contrastar el guion es de las tareas")?;
    let (title, description, refs) = task_input_parts(app, &review)?.context("contrastar el guion es de las tareas")?;
    let review_id = review.session_id.clone();
    {
        let mut running = app.auditing.lock().unwrap_or_else(PoisonError::into_inner);
        if running.get(&review_id).is_some_and(|state| state.running) {
            return Ok((202, json!({"running": true})));
        }
        running.insert(review_id.clone(), Storylining { running: true, ..Storylining::default() });
    }
    let (auditing, db, model) = (Arc::clone(&app.auditing), app.db.clone(), app.model.clone());
    let context_tokens = crate::config::get().llm.context_tokens;
    std::thread::spawn(move || {
        let outcome = (|| -> Result<()> {
            let store = Store::open(&db)?;
            let llm = crate::build_model(&model)?;
            let input = huella_engine::storyline::StoryInput {
                title: title.as_deref(),
                description: &description,
                repos: &refs,
                triage: &triage,
                declared: &declared,
            };
            huella_engine::audit::run(&store, &review, &plan, input, &told, llm.as_ref(), context_tokens)?;
            Ok(())
        })();
        let mut all = auditing.lock().unwrap_or_else(PoisonError::into_inner);
        match outcome {
            Ok(()) => {
                all.remove(&review_id);
            }
            Err(error) => {
                all.insert(review_id, Storylining { running: false, part: None, error: Some(format!("{error:#}")) });
            }
        }
    });
    Ok((202, json!({"running": true})))
}

/// Lo que se recuerda de lo comprobado: las respuestas de esta revisión y lo que
/// se sabe de cada término. `null` si recordar está desactivado.
fn learning(app: &App, review_id: &str) -> Result<Value> {
    if !crate::config::get().review.learning.unwrap_or(true) {
        return Ok(Value::Null);
    }
    let checks: serde_json::Map<String, Value> =
        app.store.checks(review_id)?.into_iter().map(|(question, verdict)| (question, json!(verdict))).collect();
    let terms: Vec<Value> = app
        .store
        .learned_terms()?
        .into_iter()
        .map(|(term, meaning, known, missed)| json!({"term": term, "meaning": meaning, "known": known, "missed": missed}))
        .collect();
    Ok(json!({"checks": checks, "terms": terms}))
}

/// El mapa de lo que has entendido de cada sistema: las clases revisadas por
/// repositorio, lo que dejó dudas, los términos y tu tiempo por momento.
fn knowledge(app: &App) -> Result<Value> {
    // La raíz del repositorio de cada carpeta, una vez por carpeta.
    let mut roots: HashMap<String, Option<String>> = HashMap::new();
    let mut repo_of = |path: &str| -> Option<String> {
        let dir = Path::new(path).parent()?.display().to_string();
        roots
            .entry(dir.clone())
            .or_insert_with(|| huella_engine::task::repo_root(Path::new(&dir)).map(|root| root.display().to_string()))
            .clone()
    };
    let split = |step_key: &str| -> Option<(String, Option<String>)> {
        let mut parts = step_key.splitn(3, '#');
        let path = parts.next()?.to_owned();
        let symbol = parts.next().filter(|symbol| *symbol != "(otros)").map(str::to_owned);
        Some((path, symbol))
    };
    let class_of = |symbol: Option<&str>| {
        symbol.and_then(|symbol| symbol.split(['.', '#', ':']).find(|part| !part.is_empty())).map(str::to_owned)
    };
    let mut classes: BTreeMap<(String, String), (BTreeSet<String>, String)> = BTreeMap::new();
    for (review, step_key, at) in app.store.known_steps("")? {
        let Some((path, symbol)) = split(&step_key) else { continue };
        let class = class_of(symbol.as_deref()).unwrap_or_else(|| path.rsplit('/').next().unwrap_or(&path).to_owned());
        let entry = classes.entry((path, class)).or_default();
        entry.0.insert(review);
        if at > entry.1 {
            entry.1 = at;
        }
    }
    let classes: Vec<Value> = classes
        .into_iter()
        .map(|((path, class), (reviews, last))| {
            let repo = repo_of(&path);
            let file = repo
                .as_deref()
                .and_then(|root| path.strip_prefix(root))
                .map_or(path.as_str(), |inside| inside.trim_start_matches('/'));
            json!({"repo": repo, "file": file, "path": path, "class": class, "reviews": reviews.len(), "last": last})
        })
        .collect();
    let doubts: Vec<Value> = app
        .store
        .doubt_steps()?
        .into_iter()
        .filter_map(|(review, step_key, at)| {
            let (path, symbol) = split(&step_key)?;
            Some(json!({"review": review, "path": path, "symbol": symbol, "at": at}))
        })
        .collect();
    let terms: Vec<Value> = app
        .store
        .learned_terms()?
        .into_iter()
        .map(|(term, meaning, known, missed)| json!({"term": term, "meaning": meaning, "known": known, "missed": missed}))
        .collect();
    let times: serde_json::Map<String, Value> = app
        .store
        .all_review_times()?
        .into_iter()
        .map(|(moment, (seconds, reviews))| (moment, json!({"seconds": seconds, "reviews": reviews})))
        .collect();
    Ok(json!({"classes": classes, "doubts": doubts, "terms": terms, "times": times}))
}

/// Las sesiones que siguieron después de la revisión y las pistas de sus comentarios.
fn add_follow_ups(app: &App, review: &SessionReview, value: &mut Value) -> Result<()> {
    let (follow_ups, hints) = huella_engine::review_loop::follow_up(&app.store, review)?;
    value["follow_ups"] = json!(follow_ups.iter().map(|f| json!({
        "session_id": f.session_id, "paths": f.paths, "last_at": f.last_at, "same_session": f.session_id == review.session_id,
    })).collect::<Vec<_>>());
    value["hints"] = json!(
        hints
            .iter()
            .map(|h| json!({"id": h.id, "quote_gone": h.quote_gone, "edited_after": h.edited_after}))
            .collect::<Vec<_>>()
    );
    Ok(())
}

/// La clase de un paso dentro de su fichero (`ruta#Clase`), para reconocerla
/// entre revisiones; sin símbolo, el fichero.
fn class_key(path: &str, symbol: Option<&str>) -> String {
    let class = symbol.and_then(|symbol| symbol.split(['.', '#', ':']).find(|part| !part.is_empty())).unwrap_or("");
    format!("{path}#{class}")
}

/// Las clases que ya se revisaron en otras revisiones (aprobadas o entendidas):
/// en cuántas y cuándo fue la última. Con eso se pueden dar por conocidas.
fn known_classes(app: &App, review_id: &str) -> Result<HashMap<String, (BTreeSet<String>, String)>> {
    let mut known: HashMap<String, (BTreeSet<String>, String)> = HashMap::new();
    for (review, step_key, at) in app.store.known_steps(review_id)? {
        // La clave del paso es `ruta#símbolo#papel`.
        let mut parts = step_key.splitn(3, '#');
        let (Some(path), Some(symbol)) = (parts.next(), parts.next()) else { continue };
        let symbol = (symbol != "(otros)").then_some(symbol);
        let entry = known.entry(class_key(path, symbol)).or_default();
        entry.0.insert(review);
        if at > entry.1 {
            entry.1 = at;
        }
    }
    Ok(known)
}

/// Si la clase de un paso ya se conoce de otras revisiones: en cuántas y la última vez.
fn known_of(known: &HashMap<String, (BTreeSet<String>, String)>, review: &SessionReview, flow: &FlowStep) -> Value {
    let key =
        class_key(&review.files[flow.file].path, flow.symbol.as_ref().map(|symbol| symbol.qualified_name.as_str()));
    known.get(&key).map_or(Value::Null, |(reviews, last)| json!({"reviews": reviews.len(), "last": last}))
}

/// Lo que se dijo entender de un paso, si fue con su contenido actual: si el
/// código cambió después, ya no vale.
fn understood_now<'a>(
    understood: &'a HashMap<String, (String, String)>,
    review: &SessionReview,
    flow: &FlowStep,
) -> Option<&'a str> {
    understood.get(&flow.key(review)).filter(|(hash, _)| *hash == flow.content_hash()).map(|(_, state)| state.as_str())
}

/// Explicarlo con tus palabras: si hace falta para aprobar (por la política del
/// repositorio y si hay pasos obligatorios) y lo que se escribió.
fn teach_back(
    app: &App,
    review_id: &str,
    policy: huella_engine::triage::TeachBack,
    triage: &[huella_engine::triage::StepTriage],
) -> Result<Value> {
    use huella_engine::triage::{Level, TeachBack};
    let required = match policy {
        TeachBack::Always => true,
        TeachBack::Must => triage.iter().any(|triaged| triaged.level == Level::Must),
        TeachBack::Optional | TeachBack::Off => false,
    };
    let explanation = app
        .store
        .review_explanation(review_id)?
        .map(|(text, skipped, at)| json!({"text": text, "skipped": skipped, "at": at}));
    Ok(json!({"policy": policy, "required": required, "explanation": explanation}))
}

/// Lo que se entiende de un paso (`clear`, `doubt` o `null` para quitarlo),
/// guardado con su contenido: si el código cambia, deja de valer.
fn set_understanding(app: &mut App, session: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let step = request["step"].as_u64().and_then(|step| usize::try_from(step).ok()).context("falta el paso")?;
    let state = match request["state"].as_str() {
        None => None,
        Some(state @ ("clear" | "doubt")) => Some(state),
        Some(_) => bail!("state debe ser clear, doubt o null"),
    };
    load_review(app, session)?;
    let (review, plan) = app.review.as_ref().context("revisión no cargada")?;
    let flow = plan.get(step).context("no hay ese paso")?;
    app.store.set_understanding(&review.session_id, &flow.key(review), &flow.content_hash(), state)?;
    Ok(json!({"saved": true}))
}

/// Suma el tiempo que se pasó en un momento de «Comprender».
fn add_time(app: &mut App, session: &str, body: &str) -> Result<Value> {
    const MOMENTS: [&str; 6] = ["orient", "predict", "walk", "investigate", "check", "explain"];
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let moment = request["moment"].as_str().filter(|moment| MOMENTS.contains(moment)).context("momento desconocido")?;
    // Más de unas horas seguidas es una pestaña olvidada, no tiempo de revisión.
    let seconds = request["seconds"].as_u64().map_or(0, |seconds| seconds.min(4 * 3600));
    if seconds == 0 {
        return Ok(json!({"saved": false}));
    }
    load_review(app, session)?;
    let review_id = app.review.as_ref().map(|(review, _)| review.session_id.clone()).context("revisión no cargada")?;
    app.store.add_review_time(&review_id, moment, u32::try_from(seconds).unwrap_or(u32::MAX))?;
    Ok(json!({"saved": true}))
}

/// La revisión explicada con tus palabras, o el motivo para saltártelo.
fn save_explanation(app: &mut App, session: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let text = request["text"].as_str().map(str::trim).unwrap_or_default();
    let skipped = request["skipped"].as_str().map(str::trim).filter(|reason| !reason.is_empty());
    if text.is_empty() && skipped.is_none() {
        bail!("escribe la explicación o por qué te la saltas");
    }
    if text.len() > 4000 || skipped.is_some_and(|reason| reason.len() > 500) {
        bail!("demasiado largo");
    }
    load_review(app, session)?;
    let review_id = app.review.as_ref().map(|(review, _)| review.session_id.clone()).context("revisión no cargada")?;
    app.store.save_review_explanation(&review_id, text, skipped)?;
    Ok(json!({"saved": true}))
}

/// Guarda la respuesta a una pregunta de comprobación y cuenta sus términos.
fn record_check(app: &mut App, session: &str, body: &str) -> Result<Value> {
    if !crate::config::get().review.learning.unwrap_or(true) {
        return Ok(json!({"saved": false}));
    }
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let question =
        request["question"].as_str().map(str::trim).filter(|q| !q.is_empty()).context("falta la pregunta")?;
    let Some(verdict @ ("yes" | "no")) = request["verdict"].as_str() else { bail!("verdict debe ser yes o no") };
    let terms: Vec<(String, String)> = request["terms"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|term| {
            Some((term["term"].as_str()?.to_owned(), term["meaning"].as_str().unwrap_or_default().to_owned()))
        })
        .take(20)
        .collect();
    load_review(app, session)?;
    let review_id = app.review.as_ref().map(|(review, _)| review.session_id.clone()).context("revisión no cargada")?;
    app.store.record_check(&review_id, question, verdict, &terms)?;
    Ok(json!({"saved": true}))
}

/// El nivel de detalle para una petición al modelo revisor: el que pide en
/// directo; si no, el que fija el repositorio de `place` en su `.huella.toml`;
/// si tampoco, `None` (el de Ajustes).
fn detail_of(request: &Value, place: Option<&Path>) -> Result<Option<huella_engine::detail::Detail>> {
    match request["detail"].as_str() {
        None | Some("") => Ok(place.and_then(huella_engine::detail::of_repo)),
        Some(code) => huella_engine::detail::Detail::parse(code).map(Some).context("nivel de detalle desconocido"),
    }
}

/// Recorrido guiado de una revisión (de una tarea o de una sesión): lo escribe un
/// hilo con el modelo configurado. Lo que se pidió sale de la tarea o de las
/// peticiones de la sesión; el guion, si lo hay, va como pista.
fn start_walkthrough(app: &mut App, session: &str, body: &str) -> Result<(u16, Value)> {
    if let Some(problem) = crate::model_problem(&app.model) {
        bail!(problem);
    }
    let request = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let think = request["think"].as_bool().filter(|think| *think);
    let detail = detail_of(&request, None)?;
    load_review(app, session)?;
    let (review, plan) = app.review.clone().context("revisión no cargada")?;
    let project = review_project(app, &review.session_id)?;
    // Sin nivel pedido, el del repositorio de la revisión.
    let detail =
        detail.or_else(|| project.as_deref().and_then(|project| huella_engine::detail::of_repo(Path::new(project))));
    let points = huella_review::attention::attention(&review, &plan);
    let Assessment { triage, .. } = assess(&app.store, &review, &plan, &points, &app.activity, project.as_deref())?;
    let declared = huella_engine::declared::for_steps(&app.store, &review, &plan)?;
    let told = task_story(app, &review, &plan, &triage, &declared)?;
    let intent = match task_input_parts(app, &review)? {
        Some((title, description, _)) => format!("{}\n{description}", title.unwrap_or_default()),
        None => review
            .turns
            .iter()
            .filter_map(|turn| turn.prompt.as_deref())
            .map(|prompt| format!("- {}", prompt.trim()))
            .collect::<Vec<_>>()
            .join("\n"),
    };
    let hints = told.as_ref().map_or_else(String::new, |story| {
        let mut hints = story.summary.clone();
        if let Some(example) = &story.example {
            let _ = write!(hints, "\nCaso de principio a fin: {}", example.scenario);
            for walk in &example.walk {
                let _ = write!(hints, "\n- {}", walk.what);
            }
        }
        hints
    });
    let review_id = review.session_id.clone();
    {
        let mut running = app.walking.lock().unwrap_or_else(PoisonError::into_inner);
        if running.get(&review_id).is_some_and(|state| state.running) {
            return Ok((202, json!({"running": true})));
        }
        running.insert(review_id.clone(), Storylining { running: true, ..Storylining::default() });
    }
    let (walking, db, model) = (Arc::clone(&app.walking), app.db.clone(), app.model.clone());
    let context_tokens = crate::config::get().llm.context_tokens;
    std::thread::spawn(move || {
        let outcome = (|| -> Result<()> {
            let store = Store::open(&db)?;
            let llm = crate::build_model_with(&model, think, detail)?;
            let input = huella_engine::walkthrough::WalkInput { intent: &intent, hints: &hints };
            huella_engine::walkthrough::generate(&store, &review, &plan, input, llm.as_ref(), context_tokens)?;
            Ok(())
        })();
        let mut all = walking.lock().unwrap_or_else(PoisonError::into_inner);
        match outcome {
            Ok(()) => {
                all.remove(&review_id);
            }
            Err(error) => {
                all.insert(review_id, Storylining { running: false, part: None, error: Some(format!("{error:#}")) });
            }
        }
    });
    Ok((202, json!({"running": true})))
}

/// Guion de la tarea: lo escribe un hilo con el modelo configurado; la revisión
/// muestra mientras tanto el guion automático.
fn start_storyline(app: &mut App, session: &str) -> Result<(u16, Value)> {
    if let Some(problem) = crate::model_problem(&app.model) {
        bail!(problem);
    }
    load_review(app, session)?;
    let (review, plan) = app.review.clone().context("revisión no cargada")?;
    let key = review.session_id.strip_prefix("task:").context("el guion es de las tareas")?.to_owned();
    let repos: Vec<huella_engine::storyline::RepoRef> =
        app.task_repos.iter().flatten().map(|repo| huella_engine::storyline::RepoRef::new(&repo.repo)).collect();
    let project = review_project(app, &review.session_id)?;
    let points = huella_review::attention::attention(&review, &plan);
    let Assessment { triage, .. } = assess(&app.store, &review, &plan, &points, &app.activity, project.as_deref())?;
    let declared = huella_engine::declared::for_steps(&app.store, &review, &plan)?;
    let task = app.store.task(&key)?.with_context(|| format!("no hay ninguna tarea {key}"))?;
    let review_id = review.session_id.clone();
    {
        let mut running = app.storylining.lock().unwrap_or_else(PoisonError::into_inner);
        if running.get(&review_id).is_some_and(|state| state.running) {
            return Ok((202, json!({"running": true})));
        }
        running.insert(review_id.clone(), Storylining { running: true, ..Storylining::default() });
    }
    let (storylining, db, model) = (Arc::clone(&app.storylining), app.db.clone(), app.model.clone());
    let context_tokens = crate::config::get().llm.context_tokens;
    std::thread::spawn(move || {
        let outcome = (|| -> Result<()> {
            let store = Store::open(&db)?;
            let llm = crate::build_model(&model)?;
            let input = huella_engine::storyline::StoryInput {
                title: task.title.as_deref(),
                description: &task.description,
                repos: &repos,
                triage: &triage,
                declared: &declared,
            };
            huella_engine::storyline::generate(
                &store,
                &review,
                &plan,
                input,
                llm.as_ref(),
                context_tokens,
                |part, total| {
                    if let Some(state) = storylining.lock().unwrap_or_else(PoisonError::into_inner).get_mut(&review_id)
                    {
                        state.part = Some((part, total));
                    }
                },
            )?;
            Ok(())
        })();
        let mut all = storylining.lock().unwrap_or_else(PoisonError::into_inner);
        match outcome {
            Ok(()) => {
                all.remove(&review_id);
            }
            Err(error) => {
                all.insert(review_id, Storylining { running: false, part: None, error: Some(format!("{error:#}")) });
            }
        }
    });
    Ok((202, json!({"running": true})))
}

/// Marca o desmarca una comprobación de la guía de un paso.
fn check_guide(app: &mut App, session: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let key = request["key"].as_str().context("falta key")?;
    let index = request["index"].as_u64().and_then(|i| usize::try_from(i).ok()).context("falta index")?;
    let done = request["done"].as_bool().context("falta done")?;
    load_review(app, session)?;
    let (review, plan) = app.review.as_ref().context("revisión no cargada")?;
    start_reviewing(app, &review.session_id, plan.len())?;
    if !app.store.set_guide_check(&review.session_id, key, index, done)? {
        bail!("el paso no tiene guía");
    }
    Ok(json!({}))
}

/// Qué código del proyecto, fuera de la sesión, usa lo que cambió cada paso.
/// Los momentos desde los que se puede ver solo lo nuevo de una tarea.
fn revisions(app: &mut App, session: &str) -> Result<Value> {
    load_review(app, session)?;
    let (review, _) = app.review.as_ref().context("revisión no cargada")?;
    let points = match &app.task_repos {
        Some(repos) => huella_engine::revisions::points(&app.store, &review.session_id, repos)?,
        None => Vec::new(),
    };
    Ok(json!({"points": points}))
}

/// Lo que cambió desde un momento. Solo vale con los repositorios de la tarea y
/// con commits: llega a `git show`.
fn changes_since(app: &mut App, session: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let heads: Vec<huella_engine::revisions::Head> =
        serde_json::from_value(request["heads"].clone()).context("faltan los commits")?;
    load_review(app, session)?;
    let (review, plan) = app.review.as_ref().context("revisión no cargada")?;
    let repos = app.task_repos.as_ref().context("solo las tareas tienen historial")?;
    for head in &heads {
        if !repos.iter().any(|repo| repo.repo == head.repo)
            || !matches!(head.sha.len(), 40 | 64)
            || !head.sha.chars().all(|c| c.is_ascii_hexdigit())
        {
            bail!("punto no válido");
        }
    }
    Ok(json!({"steps": huella_engine::revisions::changes(review, plan, &heads)}))
}

/// Dónde está definido un nombre: en una tarea, en la rama de cada repositorio; en
/// una sesión, en la copia de trabajo de su proyecto.
fn definition(app: &mut App, session: &str, params: &HashMap<String, String>) -> Result<Value> {
    use huella_engine::definition::{Lookup, SearchRoot, find};
    let name = non_empty(params.get("name")).context("falta el nombre")?;
    let from = non_empty(params.get("path")).context("falta el fichero")?;
    load_review(app, session)?;
    let (review, _) = app.review.as_ref().context("revisión no cargada")?;
    let roots: Vec<SearchRoot> = match &app.task_repos {
        Some(repos) => repos
            .iter()
            .map(|repo| SearchRoot { root: PathBuf::from(&repo.repo), reference: repo.branch_ref.clone() })
            .collect(),
        None => huella_engine::session_project(&app.store, &review.session_id)?
            .map(|project| SearchRoot { root: PathBuf::from(project), reference: None })
            .into_iter()
            .collect(),
    };
    let before = params.get("before").map(String::as_str);
    Ok(serde_json::to_value(find(review, &roots, Lookup { name: &name, from: &from, before }))?)
}

/// Lo que conviene conocer de antes para entender un paso: lo que llaman sus
/// líneas añadidas y no cambia en la revisión.
fn prior_context(app: &mut App, session: &str, params: &HashMap<String, String>) -> Result<Value> {
    use huella_engine::definition::SearchRoot;
    let index: usize = non_empty(params.get("step")).context("falta el paso")?.parse().context("paso no válido")?;
    load_review(app, session)?;
    let (review, plan) = app.review.as_ref().context("revisión no cargada")?;
    let step = plan.get(index).context("no hay ese paso")?;
    let from = review.files[step.file].path.clone();
    let added: Vec<&str> = step
        .lines
        .iter()
        .filter_map(|line| match line {
            huella_review::DiffLine::Added { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let roots: Vec<SearchRoot> = match &app.task_repos {
        Some(repos) => repos
            .iter()
            .map(|repo| SearchRoot { root: PathBuf::from(&repo.repo), reference: repo.branch_ref.clone() })
            .collect(),
        None => huella_engine::session_project(&app.store, &review.session_id)?
            .map(|project| SearchRoot { root: PathBuf::from(project), reference: None })
            .into_iter()
            .collect(),
    };
    let found = huella_engine::definition::prior_context(review, &roots, &from, &added);
    let items: Vec<Value> = found
        .into_iter()
        .map(|definition| {
            json!({
                "path": definition.path,
                "display_path": definition.display_path,
                "qualified_name": definition.qualified_name,
                "kind": definition.kind,
                "start_line": definition.start_line,
                "signature": definition.lines.first().map(|line| line.trim()),
            })
        })
        .collect();
    Ok(json!({"items": items}))
}

/// Añade a cada paso lo que ofrece a otros micros (rutas, temas) y quién lo usa
/// en `repos` y sus vecinos (`[impact] repos` de su `.huella.toml`).
fn with_remote(steps: Vec<Value>, review: &SessionReview, plan: &[FlowStep], repos: &[PathBuf]) -> Vec<Value> {
    let roots = huella_engine::contracts::search_roots(repos);
    let remote = huella_engine::contracts::remote(review, plan, &roots);
    steps
        .into_iter()
        .zip(remote)
        .map(|(mut step, found)| {
            if !found.contracts.is_empty() {
                step["remote"] = serde_json::to_value(&found).unwrap_or_default();
            }
            step
        })
        .collect()
}

fn impact(app: &mut App, session: &str) -> Result<Value> {
    load_review(app, session)?;
    if let Some(cached) = &app.impact {
        return Ok(cached.clone());
    }
    let (review, plan) = app.review.as_ref().context("revisión no cargada")?;
    // En una tarea, cada paso se busca en su propio repositorio.
    if let Some(repos) = &app.task_repos {
        let by_repo: Vec<(String, Vec<huella_engine::impact::StepImpact>)> = repos
            .iter()
            .map(|repo| (repo.repo.clone(), huella_engine::impact::impact(Path::new(&repo.repo), review, plan)))
            .collect();
        let steps: Vec<Value> = plan
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let path = &review.files[step.file].path;
                by_repo
                    .iter()
                    .find(|(repo, _)| path.starts_with(&format!("{repo}/")))
                    .and_then(|(_, found)| serde_json::to_value(&found[index]).ok())
                    .unwrap_or_else(|| json!({"name": null, "uses": [], "total": 0, "generic": false}))
            })
            .collect();
        // Entre micros: los demás repositorios de la tarea y sus vecinos.
        let roots: Vec<PathBuf> = repos.iter().map(|repo| PathBuf::from(&repo.repo)).collect();
        let steps = with_remote(steps, review, plan, &roots);
        let value = json!({"project": repos.first().map(|repo| &repo.repo), "steps": steps});
        app.impact = Some(value.clone());
        return Ok(value);
    }
    let project = huella_engine::session_project(&app.store, &review.session_id)?;
    let value = match project.as_deref().map(Path::new).filter(|path| path.is_dir()) {
        Some(project) => {
            let steps: Vec<Value> = huella_engine::impact::impact(project, review, plan)
                .iter()
                .map(|found| serde_json::to_value(found).unwrap_or_default())
                .collect();
            // En una sesión, los vecinos que declare su repositorio.
            let steps = with_remote(steps, review, plan, &[project.to_path_buf()]);
            json!({"project": project, "steps": steps})
        }
        None => json!({"project": project, "steps": [], "missing": true}),
    };
    app.impact = Some(value.clone());
    Ok(value)
}

fn feedback(app: &mut App, session: &str) -> Result<Value> {
    load_review(app, session)?;
    let (review, plan) = app.review.as_ref().context("revisión no cargada")?;
    let feedback = huella_engine::review_loop::feedback(&app.store, review, plan)?;
    Ok(json!({"markdown": feedback.markdown, "items": feedback.items}))
}

/// Pregunta a la sesión: la responde un hilo con el modelo configurado y la
/// revisión la muestra como pendiente mientras tanto.
/// Pregunta sobre un trozo de código (`path`, `quote` y, si hay, `start`/`end`):
/// la responde un hilo con el modelo configurado, como las preguntas a la sesión.
fn ask_code(app: &mut App, body: &str) -> Result<(u16, Value)> {
    if let Some(problem) = crate::model_problem(&app.model) {
        bail!(problem);
    }
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let text = |key: &str| request[key].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    let path = PathBuf::from(text("path").context("falta el fichero")?);
    let question = text("question").context("la pregunta está vacía")?;
    let quote = request["quote"].as_str().unwrap_or_default().to_owned();
    // «¿Por qué se quitó esto?»: lo quitado va aparte, `quote` es el código junto al que estaba.
    let removed = request["removed"].as_str().unwrap_or_default().to_owned();
    let place = huella_engine::code_ask::RemovedPlace::parse(request["place"].as_str().unwrap_or_default());
    let think = request["think"].as_bool().filter(|think| *think);
    let detail = detail_of(&request, Some(&path))?;
    let line = |key: &str| request[key].as_u64().and_then(|n| usize::try_from(n).ok());
    let lines = line("start").zip(line("end"));
    let key = huella_engine::normalize_path(&path, None);
    // Desde una revisión se pregunta por lo revisado, no por lo que haya en el disco.
    let content = match text("session") {
        Some(session) => {
            load_review(app, &session)?;
            reviewed_content(app, &session, &path)
        }
        None => None,
    };
    let pending = PendingCodeAsk { path: key, quote: quote.clone(), question: question.clone(), error: None };
    app.code_asking.lock().unwrap_or_else(PoisonError::into_inner).push(pending.clone());
    let (asking, db, model, sources) =
        (Arc::clone(&app.code_asking), app.db.clone(), app.model.clone(), app.sources.clone());
    std::thread::spawn(move || {
        let outcome = (|| -> Result<()> {
            let store = Store::open(&db)?;
            let llm = crate::build_model_with(&model, think, detail)?;
            huella_engine::code_ask::ask_code(
                &store,
                Some(&sources),
                llm.as_ref(),
                huella_engine::code_ask::CodeAsk {
                    path: &path,
                    quote: &quote,
                    lines,
                    question: &question,
                    reviewed: content.as_deref(),
                    removed: Some(huella_engine::code_ask::Removed { text: &removed, place }),
                },
            )?;
            Ok(())
        })();
        let mut all = asking.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) =
            all.iter().position(|p| p.path == pending.path && p.question == pending.question && p.error.is_none())
        {
            match outcome {
                Ok(()) => {
                    all.remove(index);
                }
                Err(error) => all[index].error = Some(format!("{error:#}")),
            }
        }
    });
    Ok((202, json!({"asking": true})))
}

/// Ficheros más grandes no se muestran enteros en la página de preguntar.
const MAX_CODE_FILE: usize = 2 * 1024 * 1024;

/// El contenido actual de un fichero, para preguntar sobre él.
fn code_file(params: &HashMap<String, String>) -> Result<Value> {
    let path = PathBuf::from(non_empty(params.get("path")).context("falta el fichero")?);
    let bytes = std::fs::read(&path).with_context(|| format!("no se pudo leer {}", path.display()))?;
    let truncated = bytes.len() > MAX_CODE_FILE;
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_CODE_FILE)]).into_owned();
    Ok(json!({
        "path": path,
        "lines": text.lines().collect::<Vec<_>>(),
        "truncated": truncated,
    }))
}

/// Preguntas sobre el código de un fichero, con sus líneas actuales, y las que
/// el modelo aún está respondiendo.
fn code_questions(app: &App, params: &HashMap<String, String>) -> Result<Value> {
    let path = PathBuf::from(non_empty(params.get("path")).context("falta el fichero")?);
    let key = huella_engine::normalize_path(&path, None);
    let reviewed = non_empty(params.get("session")).and_then(|session| reviewed_content(app, &session, &path));
    let located = match &reviewed {
        Some(content) => huella_engine::code_ask::questions_in(&app.store, &path, content)?,
        None => huella_engine::code_ask::questions_for(&app.store, &path)?,
    };
    let questions: Vec<Value> = located
        .into_iter()
        .map(|located| {
            let q = located.question;
            json!({
                "id": q.id,
                "question": q.question,
                "answer": q.answer,
                "model": q.model,
                "created_at": q.created_at,
                "quote": q.quote,
                "removed": q.removed,
                "lines": located.lines.map(|(start, end)| [start, end]),
            })
        })
        .collect();
    let pending: Vec<PendingCodeAsk> = app
        .code_asking
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|p| p.path == key)
        .cloned()
        .collect();
    Ok(
        json!({"questions": questions, "pending": pending, "ask_problem": crate::model_problem(&app.model), "ask_thinking": crate::settings::thinking_option(&app.model)}),
    )
}

/// El contenido de un fichero en la revisión cargada, si es esa.
fn reviewed_content(app: &App, session: &str, path: &Path) -> Option<String> {
    let (review, _) = app.review.as_ref().filter(|(review, _)| review.session_id.starts_with(session))?;
    let key = huella_engine::normalize_path(path, None);
    review.files.iter().find(|file| file.path == key).map(|file| file.after.clone())
}

/// Explica a fondo un trozo de código (`path`, `quote`, `depth`: `walk` o
/// `rules`, y si hay, `start`/`end`): la escribe un hilo con el modelo y la UI
/// la muestra como pendiente mientras tanto. Si ya hay una para ese código, se
/// devuelve sin llamar al modelo.
fn explain_code(app: &mut App, body: &str) -> Result<(u16, Value)> {
    if let Some(problem) = crate::model_problem(&app.model) {
        bail!(problem);
    }
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let text = |key: &str| request[key].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    let path = PathBuf::from(text("path").context("falta el fichero")?);
    let quote = request["quote"].as_str().unwrap_or_default().to_owned();
    if quote.trim().is_empty() {
        bail!("no hay código que explicar");
    }
    let depth_name = text("depth").unwrap_or_default();
    let depth = huella_engine::explain::Depth::parse(&depth_name).context("depth debe ser walk o rules")?;
    let think = request["think"].as_bool().filter(|think| *think);
    let detail = detail_of(&request, Some(&path))?;
    let refresh = request["refresh"].as_bool().unwrap_or(false);
    let line = |key: &str| request[key].as_u64().and_then(|n| usize::try_from(n).ok());
    let lines = line("start").zip(line("end"));
    let key = huella_engine::normalize_path(&path, None);
    let content = match text("session") {
        Some(session) => {
            load_review(app, &session)?;
            reviewed_content(app, &session, &path)
        }
        None => None,
    };
    let pending = PendingExplain { path: key, quote: quote.clone(), depth: depth_name, error: None };
    {
        let mut all = app.code_explaining.lock().unwrap_or_else(PoisonError::into_inner);
        let same = |p: &PendingExplain| p.path == pending.path && p.quote == pending.quote && p.depth == pending.depth;
        if all.iter().any(|p| same(p) && p.error.is_none()) {
            return Ok((202, json!({"explaining": true})));
        }
        all.retain(|p| !same(p));
        all.push(pending.clone());
    }
    let (explaining, db, model, sources) =
        (Arc::clone(&app.code_explaining), app.db.clone(), app.model.clone(), app.sources.clone());
    std::thread::spawn(move || {
        let outcome = (|| -> Result<()> {
            let store = Store::open(&db)?;
            let llm = crate::build_model_with(&model, think, detail)?;
            huella_engine::explain::explain_code(
                &store,
                Some(&sources),
                llm.as_ref(),
                huella_engine::explain::ExplainCode {
                    path: &path,
                    quote: &quote,
                    lines,
                    depth,
                    reviewed: content.as_deref(),
                    refresh,
                },
            )?;
            Ok(())
        })();
        let mut all = explaining.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = all.iter().position(|p| {
            p.path == pending.path && p.quote == pending.quote && p.depth == pending.depth && p.error.is_none()
        }) {
            match outcome {
                Ok(()) => {
                    all.remove(index);
                }
                Err(error) => all[index].error = Some(format!("{error:#}")),
            }
        }
    });
    Ok((202, json!({"explaining": true})))
}

/// Escribe la guía de un símbolo entero (`path`, `symbol`): primero cada
/// método y luego la clase. Mientras, `symbol/guide` dice cuántos van.
fn understand_symbol(app: &mut App, body: &str) -> Result<(u16, Value)> {
    if let Some(problem) = crate::model_problem(&app.model) {
        bail!(problem);
    }
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let text = |key: &str| request[key].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    let path = PathBuf::from(text("path").context("falta el fichero")?);
    let symbol = text("symbol").context("falta el símbolo")?;
    let think = request["think"].as_bool().filter(|think| *think);
    let detail = detail_of(&request, Some(&path))?;
    let refresh = request["refresh"].as_bool().unwrap_or(false);
    let key = huella_engine::normalize_path(&path, None);
    let pending = PendingGuide { path: key, symbol: symbol.clone(), done: 0, total: 0, error: None };
    {
        let mut all = app.understanding.lock().unwrap_or_else(PoisonError::into_inner);
        let same = |p: &PendingGuide| p.path == pending.path && p.symbol == pending.symbol;
        if all.iter().any(|p| same(p) && p.error.is_none()) {
            return Ok((202, json!({"understanding": true})));
        }
        all.retain(|p| !same(p));
        all.push(pending.clone());
    }
    let (understanding, db, model, sources) =
        (Arc::clone(&app.understanding), app.db.clone(), app.model.clone(), app.sources.clone());
    std::thread::spawn(move || {
        let same = |p: &PendingGuide| p.path == pending.path && p.symbol == pending.symbol && p.error.is_none();
        let progress = |done: usize, total: usize| {
            let mut all = understanding.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = all.iter_mut().find(|p| same(p)) {
                (entry.done, entry.total) = (done, total);
            }
        };
        let outcome = (|| -> Result<()> {
            let store = Store::open(&db)?;
            let llm = crate::build_model_with(&model, think, detail)?;
            let ask =
                huella_engine::symbol_guide::UnderstandSymbol { path: &path, symbol: &symbol, reviewed: None, refresh };
            huella_engine::symbol_guide::understand_symbol(&store, Some(&sources), llm.as_ref(), ask, &progress)?;
            Ok(())
        })();
        let mut all = understanding.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = all.iter().position(same) {
            match outcome {
                Ok(()) => {
                    all.remove(index);
                }
                Err(error) => all[index].error = Some(format!("{error:#}")),
            }
        }
    });
    Ok((202, json!({"understanding": true})))
}

/// La guía guardada de un símbolo (con si su código ha cambiado) y, si se está
/// escribiendo, cuánto lleva. `dismiss=1` olvida un error.
fn symbol_guide(app: &App, params: &HashMap<String, String>) -> Result<Value> {
    let path = PathBuf::from(non_empty(params.get("path")).context("falta el fichero")?);
    let symbol = non_empty(params.get("symbol")).context("falta el símbolo")?;
    let key = huella_engine::normalize_path(&path, None);
    let mut all = app.understanding.lock().unwrap_or_else(PoisonError::into_inner);
    if params.get("dismiss").is_some_and(|value| value == "1") {
        all.retain(|p| !(p.path == key && p.symbol == symbol && p.error.is_some()));
    }
    let pending = all.iter().find(|p| p.path == key && p.symbol == symbol).cloned();
    drop(all);
    let source = std::fs::read_to_string(&path).unwrap_or_default();
    let guide = huella_engine::symbol_guide::saved_guide(&app.store, &path, &symbol, &source)?.map(|guide| {
        json!({
            "id": guide.explanation.id,
            "symbol": guide.explanation.symbol,
            "model": guide.explanation.model,
            "created_at": guide.explanation.created_at,
            "lines": [guide.explanation.start_line, guide.explanation.end_line],
            "stale": guide.stale,
            "content": guide.content,
        })
    });
    Ok(json!({"guide": guide, "pending": pending, "ask_thinking": crate::settings::thinking_option(&app.model)}))
}

/// Explicaciones a fondo del código de un fichero, con sus líneas actuales, y
/// las que el modelo aún está escribiendo.
fn code_explanations(app: &App, params: &HashMap<String, String>) -> Result<Value> {
    let path = PathBuf::from(non_empty(params.get("path")).context("falta el fichero")?);
    let key = huella_engine::normalize_path(&path, None);
    let source = non_empty(params.get("session"))
        .and_then(|session| reviewed_content(app, &session, &path))
        .or_else(|| std::fs::read_to_string(&path).ok())
        .unwrap_or_default();
    let explanations: Vec<Value> = huella_engine::explain::explanations_in(&app.store, &path, &source)?
        .into_iter()
        .map(|located| {
            let e = located.explanation;
            json!({
                "id": e.id,
                "kind": e.kind,
                "symbol": e.symbol,
                "quote": e.quote,
                "model": e.model,
                "created_at": e.created_at,
                "lines": located.lines.map(|(start, end)| [start, end]),
                "content": located.content,
            })
        })
        .collect();
    let pending: Vec<PendingExplain> = app
        .code_explaining
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|p| p.path == key)
        .cloned()
        .collect();
    Ok(json!({"explanations": explanations, "pending": pending}))
}

/// Olvida una explicación a fondo que falló.
fn dismiss_explain(app: &App, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let (path, quote, depth) = (
        request["path"].as_str().context("falta el fichero")?,
        request["quote"].as_str().context("falta el código")?,
        request["depth"].as_str().context("falta el nivel")?,
    );
    app.code_explaining.lock().unwrap_or_else(PoisonError::into_inner).retain(|pending| {
        !(pending.error.is_some() && pending.path == path && pending.quote == quote && pending.depth == depth)
    });
    Ok(json!({}))
}

/// Olvida una pregunta sobre líneas que falló.
fn dismiss_code_ask(app: &App, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let (path, question) = (
        request["path"].as_str().context("falta el fichero")?,
        request["question"].as_str().context("falta la pregunta")?,
    );
    app.code_asking
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|pending| !(pending.error.is_some() && pending.path == path && pending.question == question));
    Ok(json!({}))
}

/// Empieza de nuevo la conversación con el modelo: la de un paso o la general.
fn clear_questions(app: &mut App, session: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let step = request["step"].as_u64().and_then(|step| usize::try_from(step).ok());
    load_review(app, session)?;
    let (review, plan) = app.review.as_ref().context("revisión no cargada")?;
    let key = step.and_then(|index| plan.get(index)).map(|flow| flow.key(review));
    let deleted = app.store.delete_questions(&review.session_id, key.as_deref())?;
    // Lo que falló en esa conversación tampoco tiene ya sentido.
    if let Some(list) = app.asking.lock().unwrap_or_else(PoisonError::into_inner).get_mut(&review.session_id) {
        list.retain(|pending| pending.error.is_none() || pending.step != step);
    }
    Ok(json!({"deleted": deleted}))
}

fn ask(app: &mut App, session: &str, body: &str) -> Result<(u16, Value)> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let question = request["question"]
        .as_str()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .context("la pregunta está vacía")?
        .to_owned();
    let step = request["step"].as_u64().and_then(|s| usize::try_from(s).ok());
    let think = request["think"].as_bool().filter(|think| *think);
    let detail = detail_of(&request, None)?;
    if let Some(problem) = crate::model_problem(&app.model) {
        bail!(problem);
    }
    load_review(app, session)?;
    let (review, plan) = app.review.clone().context("revisión no cargada")?;
    // Sin nivel pedido, el del repositorio de la revisión.
    let project = review_project(app, &review.session_id)?;
    let detail =
        detail.or_else(|| project.as_deref().and_then(|project| huella_engine::detail::of_repo(Path::new(project))));
    let session_id = review.session_id.clone();
    let background = ask_background(app, &review, &plan, step)?;
    let pending = PendingAsk { question: question.clone(), step, error: None };
    app.asking.lock().unwrap_or_else(PoisonError::into_inner).entry(session_id.clone()).or_default().push(pending);
    let (asking, db, model) = (Arc::clone(&app.asking), app.db.clone(), app.model.clone());
    std::thread::spawn(move || {
        let outcome = (|| -> Result<()> {
            let store = Store::open(&db)?;
            let extractor = crate::build_model_with(&model, think, detail)?;
            huella_engine::review_loop::ask(
                &store,
                extractor.as_ref(),
                &review,
                &plan,
                step,
                &question,
                background.as_deref(),
            )?;
            Ok(())
        })();
        let mut all = asking.lock().unwrap_or_else(PoisonError::into_inner);
        let list = all.entry(session_id).or_default();
        if let Some(index) = list.iter().position(|p| p.question == question && p.error.is_none()) {
            match outcome {
                Ok(()) => {
                    list.remove(index);
                }
                Err(error) => list[index].error = Some(format!("{error:#}")),
            }
        }
    });
    Ok((202, json!({"asking": true})))
}

fn mark(app: &mut App, session: &str, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let (key, hash) = (request["key"].as_str().context("falta key")?, request["hash"].as_str().context("falta hash")?);
    load_review(app, session)?;
    let (session_id, steps) = app
        .review
        .as_ref()
        .map(|(review, plan)| (review.session_id.clone(), plan.len()))
        .context("revisión no cargada")?;
    // `verdict` (ok, change, discard o null) o, como antes, `reviewed`.
    let verdict = match request.get("verdict") {
        Some(Value::String(text)) => Some(huella_store::Verdict::parse(text).context("veredicto desconocido")?),
        Some(Value::Null) => None,
        _ => request["reviewed"].as_bool().unwrap_or(true).then_some(huella_store::Verdict::Ok),
    };
    app.store.set_step_verdict(&session_id, key, hash, verdict)?;
    start_reviewing(app, &session_id, steps)?;
    Ok(json!({}))
}

/// Carga la revisión de la sesión salvo que sea la última cargada.
/// Carga la revisión de una sesión o, con `task:<CLAVE>`, la de una tarea
/// (trayendo antes el remoto). Se queda en memoria hasta que se pide otra.
fn load_review(app: &mut App, session: &str) -> Result<()> {
    let cached = app.review.as_ref().is_some_and(|(review, _)| review.session_id.starts_with(session));
    // Una tarea solo revisa lo que está en commits: tras uno nuevo, la de memoria
    // se queda vieja (o vacía, si se cargó antes del primero). Mirarlo es un
    // `git rev-parse` por rama, sin traer el remoto.
    let fresh = || match (&app.task_repos, &app.review_stamp) {
        (Some(repos), Some(stamp)) if session.starts_with("task:") => {
            huella_engine::task::branches_stamp(repos) == *stamp
        }
        _ => true,
    };
    if cached && fresh() {
        return Ok(());
    }
    let review = if let Some(key) = session.strip_prefix("task:") {
        let task = huella_engine::task::task_review(&app.store, &app.sources, key, true)?;
        let mut activity = Vec::new();
        for session_id in &task.sessions {
            activity.extend(huella_engine::evidence::session_activity(&app.sources, session_id)?);
        }
        app.activity = activity;
        // Si la rama ha avanzado desde la última vez, este momento queda para poder volver a él.
        // Perderlo no debe impedir revisar.
        if let Err(error) = huella_engine::revisions::record(&app.store, &task.review.session_id, &task.repos) {
            eprintln!("huella: no se pudo guardar el momento de la revisión: {error}");
        }
        app.review_stamp = Some(huella_engine::task::branches_stamp(&task.repos));
        app.task_repos = Some(task.repos);
        task.review
    } else {
        let review = huella_engine::session_review(&app.sources, session)?;
        app.activity = huella_engine::evidence::session_activity(&app.sources, &review.session_id)?;
        app.task_repos = None;
        app.review_stamp = None;
        review
    };
    let plan = huella_review::flow::plan(&review);
    app.impact = None;
    app.review = Some((review, plan));
    Ok(())
}

/// Proyecto de la revisión cargada, para su política: el repositorio de la
/// sesión o el primero de la tarea.
fn review_project(app: &App, session_id: &str) -> Result<Option<String>> {
    match &app.task_repos {
        Some(repos) if session_id.starts_with("task:") => Ok(repos.first().map(|repo| repo.repo.clone())),
        _ => Ok(huella_engine::session_project(&app.store, session_id)?),
    }
}

/// Repositorio de la tarea al que pertenece un fichero.
fn repo_of<'a>(repos: &'a [huella_engine::task::RepoSync], path: &str) -> Option<&'a huella_engine::task::RepoSync> {
    repos.iter().find(|repo| path.starts_with(&format!("{}/", repo.repo)))
}

fn status(app: &App) -> Result<Value> {
    let stats = app.store.stats()?;
    let semantic = match crate::embedder(None, None) {
        Some(embedder) => {
            let model = huella_decisions::Embedder::model_id(&embedder);
            json!({
                "model": model,
                "vectors": app.store.embedded(&model)?,
                "pending": app.store.pending_embeddings(&model, usize::MAX)?.len(),
            })
        }
        None => Value::Null,
    };
    Ok(json!({
        "stats": {
            "transcripts": stats.transcripts,
            "sessions": stats.sessions,
            "edits": stats.edits,
            "symbols": stats.anchored_symbols,
        },
        "db": app.db.display().to_string(),
        "agents": app.sources.names(),
        "semantic": semantic,
        "extractor": extractor_label(&app.model),
        "jobs": *app.jobs.lock().unwrap_or_else(PoisonError::into_inner),
    }))
}

fn open(app: &App, body: &str) -> Result<Value> {
    let request: Value = serde_json::from_str(body).context("cuerpo JSON no válido")?;
    let path = request["path"].as_str().filter(|p| p.starts_with('/')).context("falta la ruta absoluta")?;
    if !Path::new(path).exists() {
        bail!("{path} ya no existe");
    }
    let line = request["line"].as_u64().and_then(|l| usize::try_from(l).ok()).unwrap_or(1);
    crate::open_in_editor(app.editor, None, Some((path.to_owned(), line)));
    Ok(json!({}))
}

/// Lanza una tarea en un hilo; responde 409 si ya está en marcha.
fn start_job(app: &App, kind: &str) -> (u16, Value) {
    if !JOBS.contains(&kind) {
        return (404, json!({"error": format!("tarea desconocida: {kind}")}));
    }
    {
        let mut jobs = app.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        if jobs.get(kind).is_some_and(|job| job.state == "running") {
            return (409, json!({"error": "ya está en marcha"}));
        }
        jobs.insert(kind.to_owned(), Job { state: "running", ..Job::default() });
    }
    let (jobs, kind) = (Arc::clone(&app.jobs), kind.to_owned());
    let (db, sources, model) = (app.db.clone(), app.sources.clone(), app.model.clone());
    std::thread::spawn(move || {
        let progress = |done: usize, total: usize, message: Option<String>| {
            let mut all = jobs.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(job) = all.get_mut(&kind) {
                (job.done, job.total) = (done, total);
                if message.is_some() {
                    job.message = message;
                }
            }
        };
        let outcome = run_job(&kind, &db, &sources, &model, &progress);
        let mut all = jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let job = all.entry(kind).or_default();
        job.finished_at = SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
        match outcome {
            Ok(result) => {
                job.state = "done";
                job.result = Some(result);
                job.message = None;
            }
            Err(error) => {
                job.state = "failed";
                job.message = Some(format!("{error:#}"));
            }
        }
    });
    (202, json!({"started": true}))
}

fn run_job(
    kind: &str,
    db: &Path,
    projects: &huella_engine::Sources,
    model: &ModelArgs,
    progress: &dyn Fn(usize, usize, Option<String>),
) -> Result<Value> {
    let mut store = Store::open(db)?;
    match kind {
        "index" => {
            let report = huella_engine::index(&mut store, projects)?;
            Ok(
                json!({"transcripts": report.transcripts, "updated": report.updated, "new_edits": report.new_edits, "failures": report.failures}),
            )
        }
        "embed" => {
            let embedder = crate::embedder(None, None)
                .context("define el modelo en [embed] de config.toml (o HUELLA_EMBED_MODEL) y reinicia huella ui")?;
            let report = huella_engine::embeddings::embed_pending(&mut store, &embedder, 100_000, |done, total| {
                progress(done, total, None);
            })?;
            if let Some(failure) = report.failure {
                bail!("el modelo falló tras {} vectores: {failure}", report.embedded);
            }
            Ok(json!({"embedded": report.embedded, "skipped": report.skipped}))
        }
        "refactors" => {
            let report = huella_engine::refactor_bench::refactor_benchmark(&store, 600)?;
            let rows: Vec<Value> = huella_engine::refactor_bench::Refactor::ALL
                .iter()
                .filter_map(|refactor| report.by_refactor.get(refactor).map(|t| (refactor, t)))
                .map(|(refactor, tally)| json!({"label": refactor.label(), "applicable": tally.applicable, "survived": tally.survived}))
                .collect();
            Ok(json!({
                "samples": report.samples,
                "survival": report.survival(),
                "refactors": rows,
                "probes": report.probes,
                "false_positives": report.false_positives,
            }))
        }
        "extract" => {
            let extractor = crate::build_model(model)?;
            huella_engine::index(&mut store, projects)?;
            let mut seen = 0;
            let report = huella_engine::extract_decisions(
                &mut store,
                projects,
                extractor.as_ref(),
                &huella_engine::ExtractionOptions::default(),
                |conversation| {
                    seen += 1;
                    let short = &conversation.session_id[..8.min(conversation.session_id.len())];
                    progress(seen, 0, Some(format!("sesión {short}")));
                },
            )?;
            Ok(json!({
                "extracted": report.extracted,
                "unchanged": report.unchanged,
                "decisions": report.decisions,
                "failures": report.failures,
            }))
        }
        other => bail!("tarea desconocida: {other}"),
    }
}

/// Un fichero de la interfaz. Las rutas de la aplicación son de la propia
/// página: todo lo que no es un fichero es `index.html`.
fn asset(path: &str) -> Reply {
    let file = path.trim_start_matches('/');
    let found = Assets::get(file).filter(|_| !file.is_empty()).map(|asset| (file, asset));
    let Some((name, asset)) = found.or_else(|| Assets::get("index.html").map(|asset| ("index.html", asset))) else {
        let message = "falta ui/dist: compila la interfaz con `pnpm --dir ui build` o usa `--dev` con Vite";
        return Reply { status: 503, content_type: "text/plain; charset=utf-8", cache: None, body: message.into() };
    };
    Reply {
        status: 200,
        content_type: mime(name),
        // Los ficheros de assets llevan su hash en el nombre.
        cache: name.starts_with("assets/").then_some("public, max-age=31536000, immutable"),
        body: asset.data.into_owned(),
    }
}

fn json_reply(status: u16, value: &Value) -> Reply {
    Reply {
        status,
        content_type: "application/json; charset=utf-8",
        cache: Some("no-store"),
        body: value.to_string().into_bytes(),
    }
}

fn decision_json(decision: &StoredDecision) -> Value {
    json!({
        "uid": decision.uid,
        "title": decision.title,
        "decision": decision.decision,
        "rationale": decision.rationale,
        "alternatives": decision.alternatives,
        "entities": decision.entities,
        "status": decision.status,
        "superseded_by": decision.superseded_by,
        "decided_at": decision.decided_at,
        "extractor": decision.extractor,
        "session_id": decision.session_id,
        "project": decision.project,
        "scope": decision.scope,
        "scope_path": decision.scope_path,
        "overridden": decision.overridden,
    })
}

fn entry_json(entry: &HistoryEntry) -> Value {
    json!({
        "edit_id": entry.edit_id,
        "session_id": entry.session_id,
        "at": entry.at,
        "removed": entry.role == SymbolRole::Removed,
        "kind": entry.kind,
        "prompt": entry.context.prompt,
        "rationale": entry.context.rationale,
    })
}

fn session_json(listing: &huella_engine::SessionListing) -> Value {
    let summary = &listing.summary;
    json!({
        "id": summary.id,
        "agent": summary.agent,
        "project": listing.project,
        "first_at": summary.first_at,
        "last_at": summary.last_at,
        "edits": summary.edits,
        "files": summary.files,
    })
}

fn scope_of(decision: &StoredDecision) -> &'static str {
    match decision.scope.as_str() {
        "user" => "user",
        "path" => "path",
        _ => "project",
    }
}

fn found_by_name(found_by: FoundBy) -> &'static str {
    match found_by {
        FoundBy::Words => "words",
        FoundBy::Meaning => "meaning",
        FoundBy::Both => "both",
    }
}

fn editor_name(editor: Editor) -> &'static str {
    match editor {
        Editor::Zed => "zed",
        Editor::Vscode => "vscode",
    }
}

/// Qué modelo extraería decisiones, para mostrarlo.
pub fn extractor_label(model: &ModelArgs) -> String {
    match (model.provider(), &model.model()) {
        (crate::Provider::Anthropic, model) => {
            format!("anthropic:{}", model.as_deref().unwrap_or(huella_decisions::anthropic::DEFAULT_MODEL))
        }
        (crate::Provider::OpenaiCompatible, Some(model)) => format!("openai-compatible:{model}"),
        (crate::Provider::OpenaiCompatible, None) => "openai-compatible (falta --model)".to_owned(),
    }
}

fn idle() -> Job {
    Job { state: "idle", ..Job::default() }
}

fn non_empty(value: Option<&String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty()).cloned()
}

fn header(request: &Request, name: &str) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_owned())
}

fn content_type(value: &str) -> Header {
    raw_header("Content-Type", value)
}

fn raw_header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).expect("cabecera válida")
}

fn mime(name: &str) -> &'static str {
    match Path::new(name).extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

/// `a=1&b=hola%20mundo` → {a: 1, b: hola mundo}.
fn query_params(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

/// Un segmento de la ruta: en una ruta, «+» es un «+» y no un espacio.
fn path_segment(text: &str) -> String {
    percent_decode(&text.replace('+', "%2B"))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                match u8::from_str_radix(std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("zz"), 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_strings_are_decoded() {
        let params = query_params("q=rate+limit&project=%2FUsers%2Fana%2Fcanjea&x=%C3%B1&bad=%zz");
        assert_eq!(params["q"], "rate limit");
        assert_eq!(params["project"], "/Users/ana/canjea");
        assert_eq!(params["x"], "ñ");
        assert_eq!(params["bad"], "%zz");
    }

    #[test]
    fn path_segments_are_decoded_keeping_plus_signs() {
        assert_eq!(path_segment("task%3ABUGFIX%2FPAGO-1"), "task:BUGFIX/PAGO-1");
        assert_eq!(path_segment("feature+f3"), "feature+f3");
    }

    #[test]
    fn unknown_files_fall_back_to_the_app_mime_types() {
        assert_eq!(mime("assets/index-1a2b.js"), "text/javascript; charset=utf-8");
        assert_eq!(mime("fonts/geist.woff2"), "font/woff2");
        assert_eq!(mime("raro"), "application/octet-stream");
    }

    #[test]
    fn asking_without_a_model_says_what_is_missing() {
        let _config = crate::config::TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let model = |name: Option<&str>| ModelArgs {
            provider: Some(crate::Provider::OpenaiCompatible),
            model: name.map(str::to_owned),
            base_url: None,
        };
        assert!(crate::model_problem(&model(None)).is_some_and(|problem| problem.contains("HUELLA_LLM_MODEL")));
        // Sin clave también vale: un servidor local no la pide.
        assert_eq!(crate::model_problem(&model(Some("qwen2.5:7b"))), None);
    }
}
