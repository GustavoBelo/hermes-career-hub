// Local Vite dev middleware simulating the hermes-career-hub REST + SSE + Range API
// so the PWA can be developed and tested without the Rust backend running.

import type { IncomingMessage, ServerResponse } from "node:http";
import type { Plugin } from "vite";
import type {
  Approval,
  AtsAnalysisRecord,
  AtsAnalysisResult,
  ChatMessage,
  ChatThread,
  Job,
  JobStage,
  PushSubscriptionRecord,
  RadioEpisode,
  Schedule,
  UserSessionInfo,
  VoiceDeviceSettings,
  VoiceUserSettings,
} from "../api/types";

// Synthesize a short valid PCM WAV clip so <audio> + HTTP Range 206 work offline in dev.
function buildToneWav(durationSecs = 12, freqHz = 330): Buffer {
  const sampleRate = 8000;
  const numSamples = sampleRate * durationSecs;
  const dataSize = numSamples * 2;
  const buf = Buffer.alloc(44 + dataSize);
  buf.write("RIFF", 0);
  buf.writeUInt32LE(36 + dataSize, 4);
  buf.write("WAVE", 8);
  buf.write("fmt ", 12);
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20);
  buf.writeUInt16LE(1, 22);
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * 2, 28);
  buf.writeUInt16LE(2, 32);
  buf.writeUInt16LE(16, 34);
  buf.write("data", 36);
  buf.writeUInt32LE(dataSize, 40);
  for (let i = 0; i < numSamples; i++) {
    const t = i / sampleRate;
    const envelope = Math.sin(Math.PI * (t % 2) / 2);
    const sample = Math.round(Math.sin(2 * Math.PI * freqHz * t) * 4500 * envelope);
    buf.writeInt16LE(sample, 44 + i * 2);
  }
  return buf;
}

function readBody(req: IncomingMessage): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => resolve(Buffer.concat(chunks)));
    req.on("error", reject);
  });
}

function sendJson(res: ServerResponse, status: number, body: unknown, extraHeaders?: Record<string, string>) {
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    ...extraHeaders,
  });
  res.end(JSON.stringify(body));
}

function serveBufferWithRange(req: IncomingMessage, res: ServerResponse, buf: Buffer, mime: string) {
  const total = buf.length;
  const range = req.headers.range;
  if (range) {
    const match = /^bytes=(\d+)-(\d*)$/.exec(range);
    if (!match) {
      res.writeHead(416, { "Content-Range": `bytes */${total}` });
      res.end();
      return;
    }
    const start = Number(match[1]);
    const end = match[2] ? Math.min(Number(match[2]), total - 1) : total - 1;
    if (start >= total || start > end) {
      res.writeHead(416, { "Content-Range": `bytes */${total}` });
      res.end();
      return;
    }
    const slice = buf.subarray(start, end + 1);
    res.writeHead(206, {
      "Content-Type": mime,
      "Accept-Ranges": "bytes",
      "Content-Length": String(slice.length),
      "Content-Range": `bytes ${start}-${end}/${total}`,
    });
    res.end(slice);
    return;
  }
  res.writeHead(200, {
    "Content-Type": mime,
    "Accept-Ranges": "bytes",
    "Content-Length": String(total),
  });
  res.end(buf);
}

export function createMockApiPlugin(): Plugin {
  const nowIso = () => new Date().toISOString();
  const daysAgo = (d: number) => new Date(Date.now() - d * 86_400_000).toISOString();
  const hoursFromNow = (h: number) => new Date(Date.now() + h * 3_600_000).toISOString();

  let authenticated = true;
  let seq = 100;
  const nextId = (prefix: string) => `${prefix}_${++seq}`;

  const sseClients = new Set<ServerResponse>();
  const broadcast = (event: string, payload: unknown) => {
    const frame = `event: ${event}\ndata: ${JSON.stringify(payload)}\n\n`;
    for (const client of sseClients) {
      client.write(frame);
    }
  };

  const jobs: Job[] = [
    {
      id: "job_northstar",
      external_key: "ns-staff-eng",
      company: "Northstar Labs",
      title: "Staff Platform Engineer",
      stage: "awaiting_approval",
      stage_since: daysAgo(2),
      source_url: "https://jobs.example.com/northstar/staff-platform",
      location: "Remoto (Américas)",
      compensation: "145.000 - 165.000",
      currency: "USD",
      work_model: "Contrato internacional (PJ)",
      score: 91,
      dossier_path: "jobs/northstar-labs/_dossie.md",
      notes: "Forte aderência em Rust, sistemas distribuídos e observabilidade.",
      created_at: daysAgo(5),
      updated_at: daysAgo(1),
    },
    {
      id: "job_acme",
      external_key: "acme-backend",
      company: "Acme Cloud",
      title: "Senior Backend Engineer (Rust/Go)",
      stage: "interview",
      stage_since: daysAgo(4),
      source_url: "https://jobs.example.com/acme/senior-backend",
      location: "Remoto (UE / LATAM)",
      compensation: "88.000 - 98.000",
      currency: "EUR",
      work_model: "Remoto internacional",
      score: 86,
      dossier_path: "jobs/acme-cloud/_dossie.md",
      notes: "Entrevista técnica de arquitetura confirmada.",
      created_at: daysAgo(11),
      updated_at: daysAgo(2),
    },
    {
      id: "job_solstice",
      external_key: "sol-lead",
      company: "Solstice Data",
      title: "Tech Lead de Plataforma",
      stage: "triaged",
      stage_since: daysAgo(1),
      source_url: "https://jobs.example.com/solstice/tech-lead",
      location: "São Paulo (Híbrido)",
      compensation: "26.000 - 30.000/mês",
      currency: "BRL",
      work_model: "CLT / Híbrido",
      score: 82,
      dossier_path: "jobs/solstice-data/_dossie.md",
      notes: "Aguardando aprovação Portão 1 para preparar pacote.",
      created_at: daysAgo(2),
      updated_at: daysAgo(1),
    },
    {
      id: "job_veridian",
      external_key: "ver-principal",
      company: "Veridian Systems",
      title: "Principal Reliability Engineer",
      stage: "applied",
      stage_since: daysAgo(6),
      source_url: "https://jobs.example.com/veridian/principal-sre",
      location: "Londres / Remoto",
      compensation: "110.000",
      currency: "GBP",
      work_model: "Contrato internacional",
      score: 88,
      dossier_path: "jobs/veridian/_dossie.md",
      notes: "Candidatura enviada; acompanhamento previsto em 4 dias.",
      created_at: daysAgo(9),
      updated_at: daysAgo(6),
    },
  ];

  const approvals: Approval[] = [
    {
      id: "apr_gate2_ns",
      job_id: "job_northstar",
      gate: "submit",
      revision_id: "rev_9c4e21ab8f01",
      revision_number: 2,
      payload_json: {
        summary: "Pacote completo pronto para submissão na Northstar Labs.",
        letter:
          "Olá equipe Northstar Labs,\n\nAcompanho o trabalho de vocês em infraestrutura de baixa latência e gostaria de contribuir como Staff Platform Engineer, trazendo experiência direta em Rust, SQLite WAL e observabilidade em produção.",
        files: [
          {
            name: "cv-staff-platform-en.pdf",
            path: "jobs/northstar-labs/cv-staff-platform-en.pdf",
            sha256: "a4f9c21d88b03e12f90c7a1144b2a9d1e0f234567890abcdef1234567890abcd",
            bytes: 184320,
          },
          {
            name: "cover-letter-northstar.txt",
            path: "jobs/northstar-labs/cover-letter-northstar.txt",
            sha256: "7b31e804c912d44f00112233445566778899aabbccddeeff0011223344556677",
            bytes: 1420,
          },
        ],
        sha256: "a4f9c21d88b03e12f90c7a1144b2a9d1",
        authored_by: "agent",
      },
      status: "pending",
      decided_at: null,
      decided_by: null,
      decision_note: null,
      created_at: daysAgo(1),
      updated_at: daysAgo(1),
    },
    {
      id: "apr_gate1_sol",
      job_id: "job_solstice",
      gate: "prepare",
      revision_id: "rev_4d1a002b9910",
      revision_number: 1,
      payload_json: {
        summary: "Triagem concluída (score ATS estimado 82/100). Liberar preparo do pacote?",
        message_text: "Requisitos principais batem 90%; salário compatível com a faixa alvo.",
        sha256: "4d1a002b9910ffee",
        authored_by: "agent",
      },
      status: "pending",
      decided_at: null,
      decided_by: null,
      decision_note: null,
      created_at: daysAgo(1),
      updated_at: daysAgo(1),
    },
  ];

  const threads: ChatThread[] = [
    {
      id: "geral",
      kind: "general",
      slug: "geral",
      job_id: null,
      title: "#geral",
      language: "pt-BR",
      auto_tts: false,
      pinned: true,
      unread_count: 1,
      last_message_preview: "Resumo matinal pronto: 1 pacote no Portão 2 e 1 entrevista confirmada.",
      last_message_at: daysAgo(0),
      created_at: daysAgo(14),
      updated_at: daysAgo(0),
    },
    {
      id: "voice_en_us",
      kind: "voice",
      slug: "voz:en-us",
      job_id: null,
      title: "Voz · EN-US (Mock Interview)",
      language: "en-US",
      auto_tts: true,
      pinned: true,
      unread_count: 0,
      last_message_preview: "Pronto para simular system design em inglês.",
      last_message_at: daysAgo(2),
      created_at: daysAgo(14),
      updated_at: daysAgo(2),
    },
    {
      id: "thread_northstar",
      kind: "job",
      slug: "job-northstar",
      job_id: "job_northstar",
      title: "Northstar Labs · Staff Platform Engineer",
      language: "pt-BR",
      auto_tts: false,
      pinned: false,
      unread_count: 2,
      last_message_preview: "Pacote Rev. 2 pronto para confirmação no Portão 2.",
      last_message_at: daysAgo(0),
      created_at: daysAgo(5),
      updated_at: daysAgo(0),
    },
    {
      id: "thread_acme",
      kind: "job",
      slug: "job-acme",
      job_id: "job_acme",
      title: "Acme Cloud · Senior Backend Engineer",
      language: "pt-BR",
      auto_tts: false,
      pinned: false,
      unread_count: 0,
      last_message_preview: "Roteiro de perguntas para a entrevista técnica atualizado.",
      last_message_at: daysAgo(1),
      created_at: daysAgo(10),
      updated_at: daysAgo(1),
    },
  ];

  const messagesByThread: Record<string, ChatMessage[]> = {
    geral: [
      {
        id: "msg_g1",
        thread_id: "geral",
        sender_kind: "agent",
        sender_actor: "career-agent",
        role: "assistant",
        content:
          "Bom dia! Resumo da manhã:\n- **Northstar Labs** aguarda confirmação final (Portão 2 · Rev. 2).\n- **Solstice Data** entrou na fila do Portão 1.\n- Entrevista na **Acme Cloud** confirmada na agenda.",
        content_type: "text",
        metadata_json: null,
        voice_note_id: null,
        client_message_id: null,
        created_at: daysAgo(0),
      },
    ],
    voice_en_us: [
      {
        id: "msg_v1",
        thread_id: "voice_en_us",
        sender_kind: "agent",
        sender_actor: "career-agent",
        role: "assistant",
        content: "Toque em **Ligar** no topo para iniciar uma simulação ao vivo em inglês com barge-in.",
        content_type: "text",
        metadata_json: null,
        voice_note_id: null,
        client_message_id: null,
        created_at: daysAgo(2),
      },
    ],
    thread_northstar: [
      {
        id: "msg_n1",
        thread_id: "thread_northstar",
        sender_kind: "agent",
        sender_actor: "career-agent",
        role: "assistant",
        content:
          "Revisei o CV adaptado e a carta de apresentação da Northstar Labs. Score ATS estimado: **91/100** sem bloqueadores.",
        content_type: "text",
        metadata_json: null,
        voice_note_id: null,
        client_message_id: null,
        created_at: daysAgo(1),
      },
      {
        id: "msg_n2",
        thread_id: "thread_northstar",
        sender_kind: "agent",
        sender_actor: "career-agent",
        role: "assistant",
        content: "Pacote Rev. 2 aguardando sua confirmação de envio (Portão 2).",
        content_type: "approval_card",
        metadata_json: { approval_id: "apr_gate2_ns" },
        voice_note_id: null,
        client_message_id: null,
        created_at: daysAgo(0),
      },
    ],
    thread_acme: [
      {
        id: "msg_a1",
        thread_id: "thread_acme",
        sender_kind: "agent",
        sender_actor: "career-agent",
        role: "assistant",
        content: "Roteiro de perguntas sobre arquitetura distribuída e observabilidade salvo no dossiê.",
        content_type: "text",
        metadata_json: null,
        voice_note_id: null,
        client_message_id: null,
        created_at: daysAgo(1),
      },
    ],
  };

  const schedules: Schedule[] = [
    {
      id: "sch_1",
      job_id: "job_acme",
      title: "Entrevista Técnica · Acme Cloud",
      proposed_start: hoursFromNow(28),
      proposed_end: hoursFromNow(29),
      timezone: "America/Sao_Paulo",
      status: "confirmed",
      calendar_agent_status: "confirmed_no_conflict",
      external_event_id: "cal_evt_9821",
      conflict_alternatives_json: null,
      notes: "Link de vídeo enviado no convite.",
      created_at: daysAgo(3),
      updated_at: daysAgo(2),
    },
    {
      id: "sch_2",
      job_id: "job_northstar",
      title: "Conversa inicial com Recruiter · Northstar Labs",
      proposed_start: hoursFromNow(52),
      proposed_end: hoursFromNow(53),
      timezone: "America/Sao_Paulo",
      status: "proposed",
      calendar_agent_status: "awaiting_calendar_agent",
      external_event_id: null,
      conflict_alternatives_json: [
        { start: hoursFromNow(54), end: hoursFromNow(55), note: "Janela livre sugerida" },
      ],
      notes: "Aguardando checagem de conflito pelo agente de agenda.",
      created_at: daysAgo(1),
      updated_at: daysAgo(1),
    },
  ];

  const radioWavA = buildToneWav(16, 330);
  const radioWavB = buildToneWav(12, 440);
  const voiceNotesAudio = new Map<string, { buf: Buffer; mime: string }>();

  const radioEpisodes: RadioEpisode[] = [
    {
      id: "boletim-2026-12-17",
      filename: "boletim-2026-12-17.mp3",
      title: "Boletim de Carreira e Engenharia · Edição #42",
      description: "Tendências de contratação remota em Rust, observabilidade e mercado internacional.",
      published_at: daysAgo(0),
      duration_secs: 16,
      size_bytes: radioWavA.length,
      mime_type: "audio/wav",
      chapters: [
        { title: "Abertura e destaques da semana", start_secs: 0 },
        { title: "Mercado internacional de engenharia de plataforma", start_secs: 5 },
        { title: "Dica prática para entrevistas de arquitetura", start_secs: 11 },
      ],
      has_vtt: true,
      summary: "Resumo em áudio com os principais sinais de mercado e vagas de engenharia remota.",
      playback: {
        episode_id: "boletim-2026-12-17",
        position_secs: 4,
        completed: false,
        updated_at: daysAgo(0),
      },
    },
    {
      id: "boletim-2026-12-14",
      filename: "boletim-2026-12-14.mp3",
      title: "Boletim Semanal · Edição #41",
      description: "Panorama de remuneração em USD/EUR e boas práticas de currículo ATS.",
      published_at: daysAgo(3),
      duration_secs: 12,
      size_bytes: radioWavB.length,
      mime_type: "audio/wav",
      chapters: [
        { title: "Panorama salarial USD e EUR", start_secs: 0 },
        { title: "Erros comuns em parsing de PDF ATS", start_secs: 6 },
      ],
      has_vtt: true,
      summary: "Análise objetiva de contratos internacionais e parseabilidade de currículos.",
      playback: null,
    },
  ];

  const radioVtt: Record<string, string> = {
    "boletim-2026-12-17": [
      "WEBVTT",
      "",
      "00:00.000 --> 00:05.000",
      "Bem-vindo ao boletim de carreira edição quarenta e dois.",
      "",
      "00:05.000 --> 00:11.000",
      "Nesta semana vimos aumento em vagas remotas de plataforma usando Rust e sistemas distribuídos.",
      "",
      "00:11.000 --> 00:16.000",
      "Para entrevistas técnicas, destaque métricas reais de latência e redução de custo.",
    ].join("\n"),
    "boletim-2026-12-14": [
      "WEBVTT",
      "",
      "00:00.000 --> 00:06.000",
      "Contratos internacionais em dólar e euro seguem aquecidos para perfis seniores.",
      "",
      "00:06.000 --> 00:12.000",
      "Evite colunas duplas complexas para garantir leitura limpa em filtros ATS.",
    ].join("\n"),
  };

  let voiceUserSettings: VoiceUserSettings = {
    account_id: "alice",
    engine_preference: "auto",
    default_language: "pt-BR",
    auto_tts: false,
    updated_at: nowIso(),
  };

  const voiceDeviceSettings = new Map<string, VoiceDeviceSettings>();

  const pushSubscriptions: PushSubscriptionRecord[] = [];
  const atsAnalyses: AtsAnalysisRecord[] = [
    {
      id: "ats_seed_1",
      job_id: "job_northstar",
      template: "software-engineering",
      mode: "job_match",
      overall_score: 89,
      created_at: daysAgo(1),
      result_json: {
        mode: "job_match",
        template: "software-engineering",
        overall_score: 89,
        detected_resume_language: "en",
        detected_job_language: "en",
        page_count: 2,
        word_count: 540,
        dimensions: {
          parseability: { score: 96, weight: 20, weighted_points: 19.2, summary: "Texto PDF limpo em 2 páginas." },
          structure: { score: 90, weight: 10, weighted_points: 9.0, summary: "Seções padronizadas encontradas." },
          contact: { score: 100, weight: 5, weighted_points: 5.0, summary: "Contato e links identificáveis." },
          keywords: { score: 86, weight: 30, weighted_points: 25.8, summary: "Boa cobertura de Rust, SQLite e observabilidade." },
          requirements: { score: 88, weight: 15, weighted_points: 13.2, summary: "Requisitos de senioridade atendidos." },
          content_quality: { score: 82, weight: 10, weighted_points: 8.2, summary: "Métricas presentes na maioria dos bullets." },
          language_consistency: { score: 92, weight: 10, weighted_points: 9.2, summary: "Idioma consistente com a vaga." },
        },
        matched_keywords: ["rust", "sqlite", "kubernetes", "observability"],
        missing_keywords: ["grpc"],
        detected_sections: ["summary", "experience", "skills", "education"],
        missing_sections: [],
        blockers: [],
        advisories: [
          {
            code: "missing_keyword",
            severity: "advisory",
            message: "Considere destacar experiência com gRPC caso tenha trabalhado com ele.",
          },
        ],
      },
    },
  ];

  const sessions: UserSessionInfo[] = [
    {
      id: "sess_current",
      user_agent: "Navegador atual (Sessão ativa)",
      created_at: daysAgo(2),
      last_seen_at: nowIso(),
      is_current: true,
    },
    {
      id: "sess_mobile",
      user_agent: "iPhone Safari PWA · Tailnet",
      created_at: daysAgo(10),
      last_seen_at: daysAgo(0),
      is_current: false,
    },
  ];

  return {
    name: "hermes-career-hub-mock-api",
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const rawUrl = req.url ?? "";
        if (!rawUrl.startsWith("/api/v1/") && rawUrl !== "/healthz") {
          return next();
        }

        const urlObj = new URL(rawUrl, "http://127.0.0.1");
        const pathname = urlObj.pathname;
        const method = (req.method ?? "GET").toUpperCase();

        if (pathname === "/healthz") {
          return sendJson(res, 200, { status: "ok", version: "0.1.0-mock" });
        }

        const route = pathname.replace(/^\/api\/v1/, "");

        if (route === "/auth/login" && method === "POST") {
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            username?: string;
            password?: string;
          };
          if (!body.username?.trim() || !body.password?.trim()) {
            return sendJson(res, 400, { error: "Usuário e senha são obrigatórios." });
          }
          authenticated = true;
          return sendJson(res, 200, {
            user: { id: "usr_alice", username: body.username.trim(), account_id: "alice", role: "owner" },
          });
        }

        if (route === "/auth/logout" && method === "POST") {
          authenticated = false;
          return sendJson(res, 200, { status: "logged_out" });
        }

        if (!authenticated) {
          return sendJson(res, 401, { error: "Sessão expirada ou não autenticada." });
        }

        if (route === "/auth/me" && method === "GET") {
          return sendJson(res, 200, {
            kind: "user",
            actor: "alice",
            account_id: "alice",
            role: "owner",
            agent_profile: "career-agent",
            approval_mode: "two_stage",
            display_name: "Alice",
            features: { radio: true },
          });
        }

        if (route === "/auth/sessions" && method === "GET") {
          return sendJson(res, 200, { sessions });
        }

        const sessDel = /^\/auth\/sessions\/([^/]+)$/.exec(route);
        if (sessDel && method === "DELETE") {
          const idx = sessions.findIndex((s) => s.id === decodeURIComponent(sessDel[1]));
          if (idx >= 0) sessions.splice(idx, 1);
          res.writeHead(204);
          res.end();
          return;
        }

        if (route === "/dashboard/summary" && method === "GET") {
          const byStage: Record<string, number> = {};
          for (const j of jobs) byStage[j.stage] = (byStage[j.stage] ?? 0) + 1;
          return sendJson(res, 200, {
            account_id: "alice",
            total_jobs: jobs.length,
            jobs_by_stage: byStage,
            pending_approvals: approvals.filter((a) => a.status === "pending").length,
            upcoming_schedules: schedules.filter((s) => s.status !== "canceled").length,
            pending_outbox: 0,
          });
        }

        if (route === "/scoreboard/weekly" && method === "GET") {
          return sendJson(res, 200, {
            week_label: "Semana atual",
            jobs_evaluated: 14,
            applications_submitted: 5,
            interviews_scheduled: 2,
            responses_received: 3,
            approval_turnaround_hours: 1.4,
          });
        }

        // --- Jobs ---
        if (route === "/jobs" && method === "GET") {
          const stage = urlObj.searchParams.get("stage");
          const q = (urlObj.searchParams.get("q") ?? "").toLowerCase();
          const filtered = jobs.filter((j) => {
            if (stage && j.stage !== stage) return false;
            if (q && !`${j.company} ${j.title} ${j.notes ?? ""}`.toLowerCase().includes(q)) {
              return false;
            }
            return true;
          });
          return sendJson(res, 200, { jobs: filtered });
        }

        const jobStageMatch = /^\/jobs\/([^/]+)\/stage$/.exec(route);
        if (jobStageMatch && method === "POST") {
          const id = decodeURIComponent(jobStageMatch[1]);
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            stage: JobStage;
          };
          const job = jobs.find((j) => j.id === id);
          if (!job) return sendJson(res, 404, { error: "Vaga não encontrada." });
          job.stage = body.stage;
          job.stage_since = nowIso();
          job.updated_at = nowIso();
          return sendJson(res, 200, { job });
        }

        const jobDossierMatch = /^\/jobs\/([^/]+)\/dossier$/.exec(route);
        if (jobDossierMatch && method === "GET") {
          const id = decodeURIComponent(jobDossierMatch[1]);
          const job = jobs.find((j) => j.id === id);
          if (!job) return sendJson(res, 404, { error: "Vaga não encontrada." });
          const md = [
            `# ${job.company} - ${job.title}`,
            "",
            `- **Estágio:** ${job.stage}`,
            `- **Modelo:** ${job.work_model ?? "Não informado"}`,
            `- **Remuneração:** ${job.compensation ?? "A combinar"} ${job.currency ?? ""}`,
            `- **Score ATS:** ${job.score ?? "--"}/100`,
            "",
            "## Pontos fortes de aderência",
            "- Experiência comprovada em Rust, SQLite WAL e serviços de baixa pegada de RAM.",
            "- Histórico em arquitetura distribuída e operação autônoma.",
            "",
            "## Riscos e perguntas para entrevista",
            "1. Estrutura do plantão e fuso horário da equipe de plataforma.",
            "2. Critérios de evolução técnica nos primeiros 90 dias.",
            "",
            `> Nota: ${job.notes ?? "Sem observações adicionais."}`,
          ].join("\n");
          return sendJson(res, 200, {
            job_id: job.id,
            path: job.dossier_path ?? `jobs/${job.id}/_dossie.md`,
            content: md,
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            bytes: Buffer.byteLength(md, "utf-8"),
          });
        }

        // --- Approvals ---
        if (route === "/approvals" && method === "GET") {
          const status = urlObj.searchParams.get("status");
          const gate = urlObj.searchParams.get("gate");
          const jobId = urlObj.searchParams.get("job_id");
          const filtered = approvals.filter((a) => {
            if (status && a.status !== status) return false;
            if (gate && a.gate !== gate) return false;
            if (jobId && a.job_id !== jobId) return false;
            return true;
          });
          return sendJson(res, 200, { approvals: filtered });
        }

        if (route === "/approvals" && method === "POST") {
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            job_id: string;
            gate: Approval["gate"];
            revision_id?: string;
            payload_json?: Approval["payload_json"];
          };
          const maxRev = approvals
            .filter((a) => a.job_id === body.job_id && a.gate === body.gate)
            .reduce((acc, a) => Math.max(acc, a.revision_number), 0);
          const created: Approval = {
            id: nextId("apr"),
            job_id: body.job_id,
            gate: body.gate,
            revision_id: body.revision_id || nextId("rev_human"),
            revision_number: maxRev + 1,
            payload_json: body.payload_json ?? {},
            status: "pending",
            decided_at: null,
            decided_by: null,
            decision_note: null,
            created_at: nowIso(),
            updated_at: nowIso(),
          };
          approvals.unshift(created);
          broadcast("approval.created", { approval: created });
          return sendJson(res, 201, { approval: created });
        }

        const approveMatch = /^\/approvals\/([^/]+)\/decide$/.exec(route);
        if (approveMatch && method === "POST") {
          const id = decodeURIComponent(approveMatch[1]);
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            revision_id: string;
            decision: Approval["status"];
            decision_note?: string;
          };
          const item = approvals.find((a) => a.id === id);
          if (!item) return sendJson(res, 404, { error: "Aprovação não encontrada." });
          if (item.status !== "pending") {
            return sendJson(res, 409, { error: "Aprovação já decidida." });
          }
          if (item.revision_id !== body.revision_id) {
            return sendJson(res, 409, { error: "revision_id divergente." });
          }
          item.status = body.decision;
          item.decided_at = nowIso();
          item.decided_by = "alice";
          item.decision_note = body.decision_note ?? null;
          item.updated_at = nowIso();
          broadcast("approval.decided", { approval: item });
          return sendJson(res, 200, { approval: item });
        }

        // --- Schedules ---
        if (route === "/schedules" && method === "GET") {
          return sendJson(res, 200, { schedules });
        }

        // --- Chat ---
        if (route === "/chat/stream" && method === "GET") {
          res.writeHead(200, {
            "Content-Type": "text/event-stream",
            "Cache-Control": "no-cache",
            Connection: "keep-alive",
          });
          res.write(`event: ready\ndata: ${JSON.stringify({ account_id: "alice" })}\n\n`);
          sseClients.add(res);
          const keepAlive = setInterval(() => res.write(": keepalive\n\n"), 15_000);
          req.on("close", () => {
            clearInterval(keepAlive);
            sseClients.delete(res);
          });
          return;
        }

        if (route === "/chat/threads" && method === "GET") {
          return sendJson(res, 200, { threads });
        }

        if (route === "/chat/threads" && method === "POST") {
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            kind?: ChatThread["kind"];
            job_id?: string;
            title?: string;
          };
          if (body.job_id) {
            const existing = threads.find((t) => t.job_id === body.job_id);
            if (existing) return sendJson(res, 200, { thread: existing });
            const job = jobs.find((j) => j.id === body.job_id);
            const created: ChatThread = {
              id: nextId("thread"),
              kind: "job",
              slug: `job-${body.job_id}`,
              job_id: body.job_id,
              title: job ? `${job.company} · ${job.title}` : body.title || "Conversa da vaga",
              language: "pt-BR",
              auto_tts: false,
              pinned: false,
              unread_count: 0,
              last_message_preview: null,
              last_message_at: null,
              created_at: nowIso(),
              updated_at: nowIso(),
            };
            threads.push(created);
            messagesByThread[created.id] = [];
            return sendJson(res, 201, { thread: created });
          }
          const created: ChatThread = {
            id: nextId("thread"),
            kind: body.kind ?? "topic",
            slug: null,
            job_id: null,
            title: body.title || "Novo tópico",
            language: "pt-BR",
            auto_tts: false,
            pinned: false,
            unread_count: 0,
            last_message_preview: null,
            last_message_at: null,
            created_at: nowIso(),
            updated_at: nowIso(),
          };
          threads.push(created);
          messagesByThread[created.id] = [];
          return sendJson(res, 201, { thread: created });
        }

        const msgMatch = /^\/chat\/threads\/([^/]+)\/messages$/.exec(route);
        if (msgMatch && method === "GET") {
          const tid = decodeURIComponent(msgMatch[1]);
          return sendJson(res, 200, { messages: messagesByThread[tid] ?? [] });
        }

        if (msgMatch && method === "POST") {
          const tid = decodeURIComponent(msgMatch[1]);
          const thread = threads.find((t) => t.id === tid);
          if (!thread) return sendJson(res, 404, { error: "Conversa não encontrada." });
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            content: string;
            content_type?: string;
            client_message_id?: string;
          };
          const msg: ChatMessage = {
            id: nextId("msg"),
            thread_id: tid,
            sender_kind: "user",
            sender_actor: "alice",
            role: "user",
            content: body.content,
            content_type: body.content_type ?? "text",
            metadata_json: null,
            voice_note_id: null,
            client_message_id: body.client_message_id ?? null,
            created_at: nowIso(),
          };
          messagesByThread[tid] = [...(messagesByThread[tid] ?? []), msg];
          thread.last_message_preview = msg.content.slice(0, 140);
          thread.last_message_at = msg.created_at;
          broadcast("chat.message", { thread_id: tid, message: msg });

          // Simulate an async agent response in mock mode.
          setTimeout(() => {
            const reply: ChatMessage = {
              id: nextId("msg"),
              thread_id: tid,
              sender_kind: "agent",
              sender_actor: "career-agent",
              role: "assistant",
              content: `Recebido no modo local: "${msg.content.slice(0, 120)}".`,
              content_type: "text",
              metadata_json: null,
              voice_note_id: null,
              client_message_id: null,
              created_at: nowIso(),
            };
            messagesByThread[tid] = [...(messagesByThread[tid] ?? []), reply];
            thread.last_message_preview = reply.content;
            thread.last_message_at = reply.created_at;
            broadcast("chat.message", { thread_id: tid, message: reply });
          }, 450);

          return sendJson(res, 201, { thread, message: msg });
        }

        const readMatch = /^\/chat\/threads\/([^/]+)\/read$/.exec(route);
        if (readMatch && method === "POST") {
          const tid = decodeURIComponent(readMatch[1]);
          const thread = threads.find((t) => t.id === tid);
          if (thread) thread.unread_count = 0;
          const read_state = { thread_id: tid, last_read_message_id: null, last_read_at: nowIso() };
          broadcast("chat.read_state", { read_state });
          return sendJson(res, 200, { read_state });
        }

        if (route === "/chat/search" && method === "GET") {
          const q = (urlObj.searchParams.get("q") ?? "").trim().toLowerCase();
          const hits = [];
          for (const [tid, list] of Object.entries(messagesByThread)) {
            const thread = threads.find((t) => t.id === tid);
            for (const m of list) {
              if (q && m.content.toLowerCase().includes(q)) {
                hits.push({
                  message_id: m.id,
                  thread_id: tid,
                  thread_title: thread?.title ?? tid,
                  role: m.role,
                  sender_actor: m.sender_actor,
                  snippet: m.content.slice(0, 140),
                  created_at: m.created_at,
                });
              }
            }
          }
          return sendJson(res, 200, { hits });
        }

        // --- Voice & LiveKit ---
        if (route === "/voice/status" && method === "GET") {
          const did = urlObj.searchParams.get("device_id") ?? "default-device";
          const device = voiceDeviceSettings.get(did) ?? {
            device_id: did,
            stt_location: "auto",
            updated_at: nowIso(),
          };
          return sendJson(res, 200, {
            gateway_url: "http://127.0.0.1:8787",
            gateway_online: true,
            gateway_status: {
              active_engine: "gemini-live",
              active_backend: "vertex",
              ttfa_ms: 420,
              gemini_credit: {
                spent_usd: 42.5,
                limit_usd: 250,
                remaining_usd: 207.5,
                cutoff_date: "2027-03-15",
                status: "ok",
              },
              codex_quota: {
                minutes_used_5h: 3.5,
                minutes_limit_5h: 12,
                weekly_percent: 28,
                weekly_guard_percent: 85,
              },
              stt_workers: [
                { id: "omarchy", label: "Workstation STT (Tailnet)", online: true, ewma_ms: 410 },
                { id: "mac", label: "Host local STT", online: true, ewma_ms: 2850 },
              ],
            },
            gateway_error: null,
            bridge_transport: "livekit-webrtc",
            active_bridge_sessions: 0,
            voice_languages: ["pt-BR", "en-US", "en-GB", "es"],
            stt_endpoints: {
              omarchy: "https://stt-fast.example.ts.net:8881",
              mac: "https://hub.example.ts.net:8882",
            },
            user_settings: voiceUserSettings,
            device_settings: device,
          });
        }

        if (route === "/voice/settings" && method === "PUT") {
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            engine_preference?: string;
            default_language?: string;
            auto_tts?: boolean;
            device_id?: string;
            stt_location?: string;
          };
          voiceUserSettings = {
            ...voiceUserSettings,
            engine_preference: body.engine_preference ?? voiceUserSettings.engine_preference,
            default_language: body.default_language ?? voiceUserSettings.default_language,
            auto_tts: body.auto_tts ?? voiceUserSettings.auto_tts,
            updated_at: nowIso(),
          };
          let device: VoiceDeviceSettings | null = null;
          if (body.device_id) {
            device = {
              device_id: body.device_id,
              stt_location: body.stt_location ?? "auto",
              updated_at: nowIso(),
            };
            voiceDeviceSettings.set(body.device_id, device);
          }
          return sendJson(res, 200, { user_settings: voiceUserSettings, device_settings: device });
        }

        if (route === "/voice/token" && method === "POST") {
          return sendJson(res, 200, {
            livekit_url: "wss://hub.example.ts.net:8443/livekit",
            room_name: `call_alice_${Date.now()}`,
            identity: "user_alice",
            token: "mock.livekit.jwt.token",
            ttl_secs: 600,
          });
        }

        if (route === "/voice/calls" && method === "POST") {
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            thread_id?: string;
            language?: string;
            engine_preference?: string;
            stt_location?: string;
          };
          const callId = nextId("call");
          return sendJson(res, 201, {
            call: {
              id: callId,
              thread_id: body.thread_id ?? "geral",
              room_name: `call_alice_${callId}`,
              gateway_session_id: `gw_${callId}`,
              language: body.language ?? "pt-BR",
              engine_preference: body.engine_preference ?? voiceUserSettings.engine_preference,
              stt_location: body.stt_location ?? "auto",
              status: "active",
              created_at: nowIso(),
              ended_at: null,
            },
            livekit_url: "wss://hub.example.ts.net:8443/livekit",
            livekit_token: "mock.livekit.jwt.token",
            identity: "user_alice",
            gateway_live_ws_url: null,
            bridge: { mode: "mock" },
          });
        }

        const endCallMatch = /^\/voice\/calls\/([^/]+)\/end$/.exec(route);
        if (endCallMatch && method === "POST") {
          return sendJson(res, 200, {
            call: {
              id: decodeURIComponent(endCallMatch[1]),
              status: "ended",
              ended_at: nowIso(),
            },
          });
        }

        if (route === "/voice-notes" && method === "POST") {
          const raw = await readBody(req);
          const id = nextId("vn");
          const tid = urlObj.searchParams.get("thread_id") ?? "geral";
          const wav = buildToneWav(3, 520);
          voiceNotesAudio.set(id, { buf: wav, mime: "audio/wav" });
          const note = {
            id,
            thread_id: tid,
            message_id: nextId("msg"),
            filename: `${id}.webm`,
            mime_type: "audio/webm",
            size_bytes: raw.length,
            duration_secs: 3,
            language: "pt-BR",
            transcript: "Nota de voz enviada no ambiente local de desenvolvimento.",
            stt_endpoint: "mock",
            stt_status: "completed",
            stt_error: null,
            storage_rel_path: `voice/${id}.webm`,
            created_at: nowIso(),
          };
          const msg: ChatMessage = {
            id: note.message_id,
            thread_id: tid,
            sender_kind: "user",
            sender_actor: "alice",
            role: "user",
            content: note.transcript,
            content_type: "voice_note",
            metadata_json: {
              voice_note_id: id,
              filename: note.filename,
              duration_secs: 3,
              stt_status: "completed",
              audio_url: `/api/v1/voice-notes/${id}/audio`,
            },
            voice_note_id: id,
            client_message_id: null,
            created_at: nowIso(),
          };
          messagesByThread[tid] = [...(messagesByThread[tid] ?? []), msg];
          broadcast("chat.message", { thread_id: tid, message: msg });
          return sendJson(res, 201, { voice_note: note, message: msg });
        }

        const vnAudioMatch = /^\/voice-notes\/([^/]+)\/audio$/.exec(route);
        if (vnAudioMatch && method === "GET") {
          const entry = voiceNotesAudio.get(decodeURIComponent(vnAudioMatch[1]));
          return serveBufferWithRange(req, res, entry?.buf ?? radioWavB, entry?.mime ?? "audio/wav");
        }

        // --- Radio ---
        if (route === "/radio/episodes" && method === "GET") {
          return sendJson(res, 200, { episodes: radioEpisodes });
        }

        const radioStream = /^\/radio\/episodes\/([^/]+)\/stream$/.exec(route);
        if (radioStream && method === "GET") {
          const epId = decodeURIComponent(radioStream[1]);
          const buf = epId === "boletim-2026-12-14" ? radioWavB : radioWavA;
          return serveBufferWithRange(req, res, buf, "audio/wav");
        }

        const radioVttMatch = /^\/radio\/episodes\/([^/]+)\/vtt$/.exec(route);
        if (radioVttMatch && method === "GET") {
          const epId = decodeURIComponent(radioVttMatch[1]);
          const vtt = radioVtt[epId];
          if (!vtt) return sendJson(res, 404, { error: "Legenda não encontrada." });
          res.writeHead(200, { "Content-Type": "text/vtt; charset=utf-8" });
          res.end(vtt);
          return;
        }

        const radioPlayback = /^\/radio\/episodes\/([^/]+)\/playback$/.exec(route);
        if (radioPlayback && method === "PUT") {
          const epId = decodeURIComponent(radioPlayback[1]);
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            position_secs: number;
            completed: boolean;
          };
          const ep = radioEpisodes.find((e) => e.id === epId);
          const playback = {
            episode_id: epId,
            position_secs: body.position_secs,
            completed: Boolean(body.completed),
            updated_at: nowIso(),
          };
          if (ep) ep.playback = playback;
          return sendJson(res, 200, { playback });
        }

        // --- Push & Notifications ---
        if (route === "/push/vapid-public-key" && method === "GET") {
          return sendJson(res, 200, {
            enabled: true,
            public_key:
              "BEl62iUYgUivxIkv69yViEuiBIa-Ib9-SkvMeAtA3LFgDzkrxZJjSgSnfckjBJuBkr3qBUYIHBQFLXYp5Nksh8U",
          });
        }

        if (route === "/push/subscriptions" && method === "GET") {
          return sendJson(res, 200, { subscriptions: pushSubscriptions });
        }

        if (route === "/push/subscriptions" && method === "POST") {
          const body = JSON.parse((await readBody(req)).toString("utf-8") || "{}") as {
            endpoint: string;
            keys: { p256dh: string; auth: string };
            device_label?: string;
            preview_mode?: string;
            quiet_hours_start?: string;
            quiet_hours_end?: string;
          };
          const record: PushSubscriptionRecord = {
            id: nextId("push"),
            endpoint: body.endpoint,
            p256dh: body.keys.p256dh,
            auth: body.keys.auth,
            device_label: body.device_label ?? "Navegador local",
            preview_mode: body.preview_mode ?? "full",
            quiet_hours_start: body.quiet_hours_start ?? null,
            quiet_hours_end: body.quiet_hours_end ?? null,
            status: "active",
            last_error: null,
            created_at: nowIso(),
            updated_at: nowIso(),
          };
          pushSubscriptions.push(record);
          return sendJson(res, 201, { subscription: record });
        }

        const pushDel = /^\/push\/subscriptions\/([^/]+)$/.exec(route);
        if (pushDel && method === "DELETE") {
          const idx = pushSubscriptions.findIndex((s) => s.id === decodeURIComponent(pushDel[1]));
          if (idx >= 0) pushSubscriptions.splice(idx, 1);
          res.writeHead(204);
          res.end();
          return;
        }

        if (route === "/notifications/status" && method === "GET") {
          return sendJson(res, 200, {
            vapid_configured: true,
            active_subscriptions: pushSubscriptions.filter((s) => s.status === "active").length,
            expired_subscriptions: 0,
            telegram_fallback_configured: true,
            deadman_ping_configured: true,
          });
        }

        // --- Clean-room deterministic ATS endpoints ---
        if (route === "/ats/analyses" && method === "GET") {
          return sendJson(res, 200, { analyses: atsAnalyses });
        }

        if (route === "/ats/analyze" && method === "POST") {
          const raw = await readBody(req);
          const ct = String(req.headers["content-type"] ?? "");
          let jobId: string | null = null;
          let template = "software-engineering";
          if (ct.includes("application/json")) {
            const body = JSON.parse(raw.toString("utf-8") || "{}") as {
              job_id?: string;
              template?: string;
            };
            jobId = body.job_id ?? null;
            template = body.template || template;
          }
          const analysis: AtsAnalysisResult = {
            mode: jobId ? "job_match" : "general",
            template,
            overall_score: jobId ? 90 : 85,
            detected_resume_language: "en",
            detected_job_language: jobId ? "en" : null,
            page_count: 2,
            word_count: 520,
            dimensions: {
              parseability: { score: 96, weight: 20, weighted_points: 19.2, summary: "Texto selecionável limpo." },
              structure: { score: 90, weight: 10, weighted_points: 9.0, summary: "Estrutura clara e escaneável." },
              contact: { score: 100, weight: 5, weighted_points: 5.0, summary: "Contato identificável." },
              keywords: { score: 88, weight: 30, weighted_points: 26.4, summary: "Termos técnicos principais presentes." },
              requirements: { score: 86, weight: 15, weighted_points: 12.9, summary: "Alinhado à senioridade esperada." },
              content_quality: { score: 84, weight: 10, weighted_points: 8.4, summary: "Bullets objetivos com resultados." },
              language_consistency: { score: 92, weight: 10, weighted_points: 9.2, summary: "Idioma uniforme." },
            },
            matched_keywords: ["rust", "typescript", "distributed systems"],
            missing_keywords: [],
            detected_sections: ["summary", "experience", "skills", "education"],
            missing_sections: [],
            blockers: [],
            advisories: [
              {
                code: "quantify_impact",
                severity: "advisory",
                message: "Quantifique ganhos de latência p95 nos projetos mais recentes.",
              },
            ],
          };
          const record: AtsAnalysisRecord = {
            id: nextId("ats"),
            job_id: jobId,
            template,
            mode: analysis.mode,
            overall_score: analysis.overall_score,
            result_json: analysis,
            created_at: nowIso(),
          };
          atsAnalyses.unshift(record);
          return sendJson(res, 201, {
            id: record.id,
            job_id: record.job_id,
            created_at: record.created_at,
            analysis,
          });
        }

        return sendJson(res, 404, { error: `Mock endpoint not found: ${method} ${route}` });
      });
    },
  };
}
