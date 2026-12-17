import { afterEach, describe, expect, it, vi } from "vitest";
import { render, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { DossierModal } from "./DossierModal";
import { apiClient } from "../api";

describe("DossierModal", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("closes when pressing Escape", async () => {
    vi.spyOn(apiClient, "getJobDossier").mockResolvedValue({
      job_id: "job_1",
      path: "vagas/acme/_dossie.md",
      sha256: "abcdef1234567890",
      bytes: 42,
      content: "# Acme\nRole details",
    });

    const user = userEvent.setup();
    const onClose = vi.fn();

    render(<DossierModal jobId="job_1" jobTitle="Acme · Staff" onClose={onClose} />);
    await waitFor(() => expect(apiClient.getJobDossier).toHaveBeenCalledWith("job_1"));

    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
