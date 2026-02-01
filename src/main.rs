use chrono::{DateTime, Local};
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot, Mutex};

#[derive(Clone)]
struct HttpRequestInfo {
    id: usize,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
    timestamp: DateTime<Local>,
    response_tx: Option<Arc<Mutex<Option<oneshot::Sender<String>>>>>,
}

enum InputMode {
    Normal,
    SavePath,
    Response,
}

struct App {
    requests: Vec<HttpRequestInfo>,
    list_state: ListState,
    input_mode: InputMode,
    input_buffer: String,
    response_buffer: String,
    message: Option<String>,
}

impl App {
    fn new() -> Self {
        let mut list_state = ListState::default();
        list_state.select(Some(0));
        Self {
            requests: Vec::new(),
            list_state,
            input_mode: InputMode::Normal,
            input_buffer: String::new(),
            response_buffer: String::new(),
            message: None,
        }
    }

    fn next(&mut self) {
        if self.requests.is_empty() {
            return;
        }
        let i = match self.list_state.selected() {
            Some(i) => {
                if i >= self.requests.len() - 1 {
                    0
                } else {
                    i + 1
                }
            }
            None => 0,
        };
        self.list_state.select(Some(i));
    }

    fn previous(&mut self) {
        if self.requests.is_empty() {
            return;
        }
        let i = match self.list_state.selected() {
            Some(i) => {
                if i == 0 {
                    self.requests.len() - 1
                } else {
                    i - 1
                }
            }
            None => 0,
        };
        self.list_state.select(Some(i));
    }

    fn selected_request(&self) -> Option<&HttpRequestInfo> {
        self.list_state
            .selected()
            .and_then(|i| self.requests.get(i))
    }

    fn save_current_request(&self, path: &str) -> io::Result<()> {
        if let Some(req) = self.selected_request() {
            let content = format!(
                "Timestamp: {}\nMethod: {}\nPath: {}\n\nHeaders:\n{}\n\nBody:\n{}",
                req.timestamp.format("%Y-%m-%d %H:%M:%S"),
                req.method,
                req.path,
                req.headers
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k, v))
                    .collect::<Vec<_>>()
                    .join("\n"),
                req.body
            );
            std::fs::write(path, content)?;
        }
        Ok(())
    }

    async fn respond_to_current(&mut self) {
        if let Some(i) = self.list_state.selected() {
            if let Some(req) = self.requests.get_mut(i) {
                if let Some(tx_arc) = req.response_tx.take() {
                    let mut guard = tx_arc.lock().await;
                    if let Some(tx) = guard.take() {
                        let _ = tx.send(self.response_buffer.clone());
                    }
                }
            }
        }
        self.response_buffer.clear();
    }
}

async fn handle_request(
    req: Request<Incoming>,
    tx: mpsc::Sender<HttpRequestInfo>,
    id: usize,
) -> Result<Response<Full<Bytes>>, hyper::Error> {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
        .collect();

    let body_bytes = req.collect().await?.to_bytes();
    let body = String::from_utf8_lossy(&body_bytes).to_string();

    let (response_tx, response_rx) = oneshot::channel::<String>();

    let info = HttpRequestInfo {
        id,
        method,
        path,
        headers,
        body,
        timestamp: Local::now(),
        response_tx: Some(Arc::new(Mutex::new(Some(response_tx)))),
    };

    let _ = tx.send(info).await;

    let response_body = match response_rx.await {
        Ok(body) => body,
        Err(_) => "Request handler closed".to_string(),
    };

    Ok(Response::new(Full::new(Bytes::from(response_body))))
}

async fn run_server(tx: mpsc::Sender<HttpRequestInfo>, port: u16) {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = TcpListener::bind(addr).await.unwrap();

    let id_counter = Arc::new(Mutex::new(0usize));

    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let io = TokioIo::new(stream);
        let tx = tx.clone();
        let id_counter = id_counter.clone();

        tokio::spawn(async move {
            let id = {
                let mut counter = id_counter.lock().await;
                *counter += 1;
                *counter
            };

            let service = service_fn(move |req| {
                let tx = tx.clone();
                handle_request(req, tx, id)
            });

            if let Err(err) = http1::Builder::new().serve_connection(io, service).await {
                eprintln!("Error serving connection: {:?}", err);
            }
        });
    }
}

fn ui(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(30), Constraint::Percentage(70)])
        .split(f.area());

    // Left panel - Request list
    let items: Vec<ListItem> = app
        .requests
        .iter()
        .map(|req| {
            let has_pending = req.response_tx.is_some();
            let indicator = if has_pending { "●" } else { " " };
            ListItem::new(Line::from(vec![
                Span::styled(
                    indicator,
                    Style::default().fg(if has_pending {
                        Color::Yellow
                    } else {
                        Color::DarkGray
                    }),
                ),
                Span::raw(" "),
                Span::styled(
                    format!("{:6}", req.method),
                    Style::default().fg(Color::Cyan),
                ),
                Span::raw(" "),
                Span::raw(&req.path),
            ]))
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Requests (↑↓/jk) "),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    f.render_stateful_widget(list, chunks[0], &mut app.list_state);

    // Right panel - Request details
    let detail_content = if let Some(req) = app.selected_request() {
        let mut lines = vec![
            Line::from(vec![
                Span::styled("Timestamp: ", Style::default().fg(Color::Yellow)),
                Span::raw(req.timestamp.format("%Y-%m-%d %H:%M:%S%.3f").to_string()),
            ]),
            Line::from(vec![
                Span::styled("Method: ", Style::default().fg(Color::Yellow)),
                Span::styled(&req.method, Style::default().fg(Color::Cyan)),
            ]),
            Line::from(vec![
                Span::styled("Path: ", Style::default().fg(Color::Yellow)),
                Span::raw(&req.path),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "Headers:",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )),
        ];

        for (key, value) in &req.headers {
            lines.push(Line::from(vec![
                Span::styled(format!("  {}: ", key), Style::default().fg(Color::Green)),
                Span::raw(value),
            ]));
        }

        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Body:",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(req.body.clone()));

        lines
    } else {
        vec![Line::from("No request selected")]
    };

    let details = Paragraph::new(detail_content)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Request Details "),
        )
        .wrap(Wrap { trim: false });

    f.render_widget(details, chunks[1]);

    // Status bar with message
    if let Some(msg) = &app.message {
        let area = centered_rect(60, 3, f.area());
        let msg_widget = Paragraph::new(msg.as_str())
            .style(Style::default().fg(Color::Green))
            .block(Block::default().borders(Borders::ALL).title(" Message "));
        f.render_widget(Clear, area);
        f.render_widget(msg_widget, area);
    }

    // Save path modal
    if matches!(app.input_mode, InputMode::SavePath) {
        let area = centered_rect(60, 5, f.area());
        let cwd = std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default();

        let input_text = if app.input_buffer.is_empty() {
            Span::styled(&cwd, Style::default().fg(Color::DarkGray))
        } else {
            Span::raw(&app.input_buffer)
        };

        let input = Paragraph::new(Line::from(input_text)).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Save Path (Enter to confirm, Esc to cancel) "),
        );

        f.render_widget(Clear, area);
        f.render_widget(input, area);
    }

    // Response modal
    if matches!(app.input_mode, InputMode::Response) {
        let area = centered_rect(70, 10, f.area());
        let input = Paragraph::new(app.response_buffer.as_str())
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Response Body (Enter to send, Esc to cancel) "),
            )
            .wrap(Wrap { trim: false });

        f.render_widget(Clear, area);
        f.render_widget(input, area);
    }
}

fn centered_rect(percent_x: u16, height: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length((r.height.saturating_sub(height)) / 2),
            Constraint::Length(height),
            Constraint::Min(0),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

fn prompt_for_port(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<u16> {
    let mut port_input = String::new();
    let default_port = "1234";

    loop {
        terminal.draw(|f| {
            let area = centered_rect(50, 5, f.area());

            let display_text = if port_input.is_empty() {
                Span::styled(default_port, Style::default().fg(Color::DarkGray))
            } else {
                Span::raw(&port_input)
            };

            let input = Paragraph::new(Line::from(display_text))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" Enter Port (Enter to confirm, Esc to use default) "),
                )
                .style(Style::default());

            f.render_widget(Clear, area);
            f.render_widget(input, area);
        })?;

        if event::poll(std::time::Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                match key.code {
                    KeyCode::Enter => {
                        let port_str = if port_input.is_empty() {
                            default_port
                        } else {
                            &port_input
                        };
                        if let Ok(port) = port_str.parse::<u16>() {
                            return Ok(port);
                        }
                        port_input.clear();
                    }
                    KeyCode::Esc => {
                        return Ok(1234);
                    }
                    KeyCode::Char(c) if c.is_ascii_digit() => {
                        if port_input.len() < 5 {
                            port_input.push(c);
                        }
                    }
                    KeyCode::Backspace => {
                        port_input.pop();
                    }
                    _ => {}
                }
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let port = prompt_for_port(&mut terminal)?;

    let (tx, mut rx) = mpsc::channel::<HttpRequestInfo>(100);

    tokio::spawn(run_server(tx, port));

    let app = Arc::new(Mutex::new(App::new()));
    {
        let mut app = app.lock().await;
        app.message = Some(format!("Listening on port {}", port));
    }

    let result = run_app(&mut terminal, app.clone(), &mut rx).await;

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    if let Err(err) = result {
        eprintln!("{:?}", err);
    }

    Ok(())
}

async fn run_app(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: Arc<Mutex<App>>,
    rx: &mut mpsc::Receiver<HttpRequestInfo>,
) -> io::Result<()> {
    loop {
        {
            let mut app = app.lock().await;
            terminal.draw(|f| ui(f, &mut app))?;
        }

        tokio::select! {
            Some(req) = rx.recv() => {
                let mut app = app.lock().await;
                app.requests.push(req);
                if app.requests.len() == 1 {
                    app.list_state.select(Some(0));
                }
            }
            _ = tokio::time::sleep(tokio::time::Duration::from_millis(50)) => {
                if event::poll(std::time::Duration::from_millis(0))? {
                    if let Event::Key(key) = event::read()? {
                        let mut app = app.lock().await;

                        // Clear message on any keypress
                        app.message = None;

                        match app.input_mode {
                            InputMode::Normal => {
                                match key.code {
                                    KeyCode::Char('q') => return Ok(()),
                                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return Ok(()),
                                    KeyCode::Down | KeyCode::Char('j') => app.next(),
                                    KeyCode::Up | KeyCode::Char('k') => app.previous(),
                                    KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                        app.input_mode = InputMode::SavePath;
                                        app.input_buffer.clear();
                                    }
                                    KeyCode::Enter => {
                                        if app.selected_request().map(|r| r.response_tx.is_some()).unwrap_or(false) {
                                            app.input_mode = InputMode::Response;
                                            app.response_buffer.clear();
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            InputMode::SavePath => {
                                match key.code {
                                    KeyCode::Enter => {
                                        let path = if app.input_buffer.is_empty() {
                                            std::env::current_dir()
                                                .map(|p| p.join("request.txt").display().to_string())
                                                .unwrap_or_else(|_| "request.txt".to_string())
                                        } else {
                                            app.input_buffer.clone()
                                        };
                                        match app.save_current_request(&path) {
                                            Ok(_) => app.message = Some(format!("Saved to {}", path)),
                                            Err(e) => app.message = Some(format!("Error: {}", e)),
                                        }
                                        app.input_mode = InputMode::Normal;
                                        app.input_buffer.clear();
                                    }
                                    KeyCode::Esc => {
                                        app.input_mode = InputMode::Normal;
                                        app.input_buffer.clear();
                                    }
                                    KeyCode::Char(c) => {
                                        app.input_buffer.push(c);
                                    }
                                    KeyCode::Backspace => {
                                        app.input_buffer.pop();
                                    }
                                    _ => {}
                                }
                            }
                            InputMode::Response => {
                                match key.code {
                                    KeyCode::Enter => {
                                        app.respond_to_current().await;
                                        app.message = Some("Response sent".to_string());
                                        app.input_mode = InputMode::Normal;
                                    }
                                    KeyCode::Esc => {
                                        app.input_mode = InputMode::Normal;
                                        app.response_buffer.clear();
                                    }
                                    KeyCode::Char(c) => {
                                        app.response_buffer.push(c);
                                    }
                                    KeyCode::Backspace => {
                                        app.response_buffer.pop();
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
