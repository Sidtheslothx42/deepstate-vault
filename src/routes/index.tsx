import { createFileRoute } from "@tanstack/react-router";
import { VaultDesk } from "@/components/vault-desk";

export const Route = createFileRoute("/")({ component: Home });

function Home() {
  return <VaultDesk />;
}
