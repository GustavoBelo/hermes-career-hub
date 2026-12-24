import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ApprovalCard } from "./ApprovalCard";
import { apiClient } from "../api";
import type { Approval, Job } from "../api/types";

const sampleJob: Job = {
  id: "job_northstar",
  external_key: "ns-1",
  company: "Northstar Labs",
  title: "Staff Platform Engineer",
  stage: "awaiting_approval",
  stage_since: "2026-12-16T10:00:00Z",
  source_url: null,
  location: "Remoto",
  compensation: "150.000",
  currency: "USD",
  work_model: "PJ",
  score: 91,
  dossier_path: "jobs/northstar/_dossie.md",
  notes: null,
  created_at: "2026-12-15T10:00:00Z",
  updated_at: "2026-12-16T10:00:00Z",
};

const gate2Approval: Approval = {
  id: "apr_gate2",
  job_id: "job_northstar",
  gate: "submit",
  revision_id: "rev_9c4e21ab8f01",
  revision_number: 2,
  payload_json: {
    summary: "Pacote completo pronto para envio.",
    letter: "Texto original da carta de apresentação.",
    sha256: "a4f9c21d88b03e12f90c7a1144b2a9d1",
    files: [
      {
        name: "cv-staff-en.pdf",
        sha256: "a4f9c21d88b03e12",
        bytes: 120_000,
      },
    ],
    authored_by: "agent",
  },
  status: "pending",
  decided_at: null,
  decided_by: null,
  decision_note: null,
  created_at: "2026-12-16T10:00:00Z",
  updated_at: "2026-12-16T10:00:00Z",
};

describe("ApprovalCard Gate 2 2-tap confirmation & inline revision", () => {
  it("requires 2 taps for Gate 2 and displays revision, files, and sha256[:8] before deciding", async () => {
    const user = userEvent.setup();
    const onDecide = vi.fn().mockResolvedValue(undefined);
    const onCreateRevision = vi.fn().mockResolvedValue(undefined);

    render(
      <ApprovalCard
        approval={gate2Approval}
        job={sampleJob}
        onDecide={onDecide}
        onCreateRevision={onCreateRevision}
      />,
    );

    // 1st tap arms the Gate 2 confirmation without calling the decide endpoint.
    await user.click(screen.getByRole("button", { name: /Aprovar envio \(1\/2\)/i }));
    expect(onDecide).not.toHaveBeenCalled();

    const confirmRegion = screen.getByRole("region", {
      name: /Confirmação em dois toques do Portão 2/i,
    });
    expect(confirmRegion).toHaveTextContent("Rev. 2");
    expect(confirmRegion).toHaveTextContent("a4f9c21d");
    expect(confirmRegion).toHaveTextContent("cv-staff-en.pdf");

    // Cancel disarms without submitting.
    await user.click(screen.getByRole("button", { name: /^Cancelar$/i }));
    expect(onDecide).not.toHaveBeenCalled();

    // Re-arm and complete 2nd tap.
    await user.click(screen.getByRole("button", { name: /Aprovar envio \(1\/2\)/i }));
    await user.click(screen.getByRole("button", { name: /Confirmar envio definitivo/i }));

    expect(onDecide).toHaveBeenCalledTimes(1);
    expect(onDecide).toHaveBeenCalledWith(gate2Approval, "approved", undefined);
  });

  it("creates a new human-authored revision when edited inline", async () => {
    const user = userEvent.setup();
    const onDecide = vi.fn().mockResolvedValue(undefined);
    const onCreateRevision = vi.fn().mockResolvedValue(undefined);

    render(
      <ApprovalCard
        approval={gate2Approval}
        job={sampleJob}
        onDecide={onDecide}
        onCreateRevision={onCreateRevision}
      />,
    );

    await user.click(screen.getByRole("button", { name: /Editar \(nova revisão\)/i }));
    const textarea = screen.getByLabelText(/Editar conteúdo/i);
    await user.clear(textarea);
    await user.type(textarea, "Carta revisada manualmente.");
    await user.click(screen.getByRole("button", { name: /Salvar como Rev\. 3/i }));

    expect(onCreateRevision).toHaveBeenCalledTimes(1);
    expect(onCreateRevision).toHaveBeenCalledWith(
      gate2Approval,
      expect.objectContaining({
        letter: "Carta revisada manualmente.",
        authored_by: "human",
        parent_revision_id: "rev_9c4e21ab8f01",
      }),
    );
  });

  it("opens a package PDF inside the app, page by page until the last one", async () => {
    URL.createObjectURL = vi.fn(() => `blob:${Math.random()}`);
    URL.revokeObjectURL = vi.fn();
    const page = new Blob(["x"], { type: "image/png" });
    const getFile = vi
      .spyOn(apiClient, "getApprovalFile")
      .mockImplementation(async (_id, _index, n) => (n && n > 2 ? null : page));
    const files = [{ name: "tela.png" }, { name: "cv.pdf", path: "/repo/cv.pdf" }];
    render(
      <ApprovalCard
        approval={{ ...gate2Approval, payload_json: { files } }}
        job={sampleJob}
        onDecide={vi.fn()}
        onCreateRevision={vi.fn()}
      />,
    );

    // Without a path there is nothing to fetch, so it stays plain text.
    expect(screen.queryByRole("button", { name: "tela.png" })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "cv.pdf" }));

    expect(await screen.findByText("Fim do arquivo · 2 páginas")).toBeInTheDocument();
    expect(screen.getAllByRole("img")).toHaveLength(2);
    expect(getFile).toHaveBeenLastCalledWith("apr_gate2", 1, 3);
    await userEvent.click(screen.getByRole("button", { name: "Fechar arquivo" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});

describe("ApprovalCard curation_only mode (Julia)", () => {
  const curationJob: Job = {
    ...sampleJob,
    id: "job_granado",
    company: "Granado",
    title: "Analista de Marketing Pleno",
    stage: "new",
    source_url: "https://granado.gupy.io/jobs/13021210",
    location: "São Paulo - SP",
    work_model: "presencial",
    score: 94,
    dossier_path: null,
  };

  const curationApproval: Approval = {
    ...gate2Approval,
    id: "apr_cur_1",
    job_id: "job_granado",
    gate: "prepare",
    revision_id: "cur_1",
    revision_number: 1,
    payload_json: {
      summary: "Eventos, parcerias estratégicas com marcas e influenciadores e negociação de contratos.",
      deadline: "09/02/2027",
      authored_by: "agent",
    },
  };

  it("renders curation buttons, job link, and reason chips without Gate 1/2 jargon", async () => {
    const user = userEvent.setup();
    const onDecide = vi.fn().mockResolvedValue(undefined);
    const onMarkApplied = vi.fn().mockResolvedValue(undefined);

    render(
      <ApprovalCard
        approval={curationApproval}
        job={curationJob}
        approvalMode="curation_only"
        onDecide={onDecide}
        onCreateRevision={vi.fn()}
        onMarkApplied={onMarkApplied}
      />,
    );

    expect(screen.getByText("Curadoria")).toBeInTheDocument();
    expect(screen.queryByText(/Portão/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/Editar \(nova revisão\)/i)).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: /Ver vaga/i })).toHaveAttribute(
      "href",
      "https://granado.gupy.io/jobs/13021210",
    );
    expect(screen.getByText(/Prazo: 09\/02\/2027/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /Tenho interesse/i }));
    expect(onDecide).toHaveBeenCalledWith(curationApproval, "approved", undefined);

    await user.click(screen.getByRole("button", { name: /Já me candidatei/i }));
    expect(onMarkApplied).toHaveBeenCalledWith(curationApproval, undefined);

    await user.click(screen.getByRole("button", { name: "Longe / presencial" }));
    await user.click(screen.getByRole("button", { name: /Não é para mim/i }));
    expect(onDecide).toHaveBeenLastCalledWith(curationApproval, "rejected", "Longe / presencial");
  });

  it("renders a CV-ready curation card with preview/download and without repeating Tenho interesse", async () => {
    URL.createObjectURL = vi.fn(() => "blob:cv-download");
    URL.revokeObjectURL = vi.fn();
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    try {
      const user = userEvent.setup();
      const onMarkApplied = vi.fn().mockResolvedValue(undefined);
      const pdfBlob = new Blob(["%PDF-1.4"], { type: "application/pdf" });
      const imgBlob = new Blob(["png"], { type: "image/png" });
      const getFile = vi
        .spyOn(apiClient, "getApprovalFile")
        .mockImplementation(async (_id, _index, page) =>
          page === undefined ? pdfBlob : page === 1 ? imgBlob : null,
        );

      const cvApproval: Approval = {
        ...curationApproval,
        id: "apr_cur_cv",
        revision_id: "kate-cv-granado",
        revision_number: 2,
        payload_json: {
          kind: "cv_ready",
          summary: "CV ATS adaptado destacando parcerias e eventos.",
          files: [
            {
              name: "cv-julia-millan-granado.pdf",
              path: "vagas/gupy-13021210/cv-julia-millan-granado.pdf",
              sha256: "1234567890abcdef",
              bytes: 42_000,
            },
          ],
          authored_by: "agent",
        },
      };

      render(
        <ApprovalCard
          approval={cvApproval}
          job={curationJob}
          approvalMode="curation_only"
          onDecide={vi.fn()}
          onCreateRevision={vi.fn()}
          onMarkApplied={onMarkApplied}
        />,
      );

      expect(screen.getByText("CV ATS pronto")).toBeInTheDocument();
      expect(screen.getByText("Pronto para envio")).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /Tenho interesse/i })).not.toBeInTheDocument();

      await user.click(screen.getByRole("button", { name: "cv-julia-millan-granado.pdf" }));
      expect(await screen.findByText("Fim do arquivo · 1 página")).toBeInTheDocument();
      await user.click(screen.getByRole("button", { name: /Baixar/i }));
      expect(getFile).toHaveBeenCalledWith("apr_cur_cv", 0);
      expect(clickSpy).toHaveBeenCalledTimes(1);
      await user.click(screen.getByRole("button", { name: "Fechar arquivo" }));

      await user.click(screen.getByRole("button", { name: /Já me candidatei/i }));
      expect(onMarkApplied).toHaveBeenCalledWith(cvApproval, undefined);
    } finally {
      clickSpy.mockRestore();
    }
  });
});
