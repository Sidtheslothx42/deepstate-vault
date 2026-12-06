import { useState } from "react";
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  Check,
  Copy,
  Landmark,
  RotateCcw,
  Shield,
} from "lucide-react";
import {
  EXECUTE_MESSAGES,
  MAX_FEE_BPS,
  UNBONDING_DAYS,
  VALIDATOR,
  advance,
  claim,
  deposit,
  formatUnits,
  freshDesk,
  harvest,
  instantiateMessage,
  parseUnits,
  personPending,
  release,
  reservedNow,
  runRound,
  splitFee,
  withdraw,
  type Desk,
  type Person,
} from "@/lib/vault-model";

const STEPS = [
  ["Deposit", "Send uluna"],
  ["Delegate", "House validator"],
  ["Harvest", "Claim rewards"],
  ["Fee", "Treasury skim"],
  ["Swap", "Buy DeepState"],
  ["Claim", "Pro-rata payout"],
];

export function VaultDesk() {
  const [desk, setDesk] = useState<Desk>(freshDesk);
  const [amounts, setAmounts] = useState<Record<string, string>>({ alice: "750", bob: "250" });
  const [reward, setReward] = useState("100");
  const [copied, setCopied] = useState<string | null>(null);

  const reserved = reservedNow(desk);
  const unclaimed = desk.indexed - desk.claimed;
  const example = splitFee(100n * 1_000_000n, desk.feeBps);
  const exampleDeep = example.swap * desk.rate;

  async function copy(id: string, text: string) {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(id);
      window.setTimeout(() => setCopied(null), 1600);
    } catch {
      setCopied(null);
    }
  }

  return (
    <main className="mx-auto flex w-full max-w-5xl flex-col gap-8 px-4 py-8 sm:px-6 sm:py-10">
      <header className="flex flex-col gap-4">
        <p className="text-sm font-medium tracking-widest text-primary uppercase">phoenix-1</p>
        <div className="flex flex-col gap-3">
          <h1 className="font-serif text-4xl leading-tight text-fg sm:text-5xl">
            DeepState Vault
          </h1>
          <p className="max-w-2xl text-base text-muted">
            Deposit LUNA. It is staked with the house validator. Staking rewards are skimmed
            for the treasury, then bought into DeepState and paid to depositors. Principal is
            not sold and not compounded.
          </p>
        </div>
        <div className="flex flex-col gap-2 rounded-card border border-line bg-surface px-4 py-3 sm:flex-row sm:items-center sm:justify-between">
          <div className="flex items-start gap-3">
            <Shield className="mt-0.5 size-5 shrink-0 text-primary" aria-hidden />
            <div>
              <p className="text-sm text-muted">House validator, fixed after instantiate</p>
              <p className="text-sm break-all text-fg">{VALIDATOR}</p>
            </div>
          </div>
          <button
            type="button"
            className="inline-flex h-11 items-center justify-center gap-2 rounded-card border border-line bg-surface-2 px-4 text-sm text-fg"
            onClick={() => copy("validator", VALIDATOR)}
          >
            {copied === "validator" ? <Check className="size-4" /> : <Copy className="size-4" />}
            {copied === "validator" ? "Copied" : "Copy"}
          </button>
        </div>
      </header>

      <ol className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-6">
        {STEPS.map(([title, detail], index) => (
          <li key={title} className="rounded-card border border-line bg-surface px-3 py-3">
            <p className="text-xs text-muted">0{index + 1}</p>
            <p className="mt-1 font-medium text-fg">{title}</p>
            <p className="text-sm text-muted">{detail}</p>
          </li>
        ))}
      </ol>

      <section className="grid gap-4 lg:grid-cols-5">
        <div className="flex flex-col gap-4 lg:col-span-3">
          {desk.people.map((person) => (
            <Depositor
              key={person.id}
              desk={desk}
              person={person}
              amount={amounts[person.id] ?? ""}
              onAmount={(value) => setAmounts((current) => ({ ...current, [person.id]: value }))}
              onDeposit={() => {
                const parsed = parseUnits(amounts[person.id] ?? "");
                if (parsed === null) {
                  setDesk((current) => ({ ...current, note: "Use a LUNA amount with up to 6 decimals." }));
                  return;
                }
                setDesk((current) => deposit(current, person.id, parsed));
              }}
              onWithdraw={() => {
                const parsed = parseUnits(amounts[person.id] ?? "");
                if (parsed === null) {
                  setDesk((current) => ({ ...current, note: "Use a LUNA amount with up to 6 decimals." }));
                  return;
                }
                setDesk((current) => withdraw(current, person.id, parsed));
              }}
              onClaim={() => setDesk((current) => claim(current, person.id))}
              onRelease={() => setDesk((current) => release(current, person.id))}
            />
          ))}
        </div>

        <div className="flex flex-col gap-4 lg:col-span-2">
          <section className="rounded-card border border-line bg-surface p-4">
            <div className="flex items-center gap-2">
              <Landmark className="size-5 text-primary" aria-hidden />
              <h2 className="font-serif text-2xl text-fg">Vault</h2>
            </div>
            <dl className="mt-4 grid grid-cols-2 gap-3">
              <Stat label="Delegated" value={`${formatUnits(desk.delegated)} LUNA`} />
              <Stat label="Shares" value={formatUnits(desk.totalShares)} />
              <Stat label="Reserved" value={`${formatUnits(reserved)} LUNA`} />
              <Stat label="Treasury" value={`${formatUnits(desk.treasury)} LUNA`} />
              <Stat label="DeepState bought" value={formatUnits(desk.indexed)} />
              <Stat label="Still claimable" value={formatUnits(unclaimed)} />
            </dl>
            <p className="mt-4 text-sm text-muted">Day {desk.day}. Unbonding takes {UNBONDING_DAYS} days.</p>
            <div className="mt-4 flex flex-col gap-2 sm:flex-row">
              <button
                type="button"
                className="inline-flex h-11 flex-1 items-center justify-center rounded-card border border-line bg-surface-2 px-3 text-sm text-fg"
                onClick={() => setDesk((current) => advance(current, UNBONDING_DAYS))}
              >
                Advance 21 days
              </button>
              <button
                type="button"
                className="inline-flex h-11 items-center justify-center gap-2 rounded-card border border-line px-3 text-sm text-muted"
                onClick={() => setDesk(freshDesk())}
              >
                <RotateCcw className="size-4" aria-hidden />
                Reset
              </button>
            </div>
          </section>

          <section className="rounded-card border border-line bg-surface p-4">
            <h2 className="font-serif text-2xl text-fg">Harvest</h2>
            <p className="mt-1 text-sm text-muted">
              Staking reward in, fee out, the rest swapped at {desk.rate.toString()} DeepState per LUNA.
            </p>
            <label className="mt-4 block text-sm text-muted" htmlFor="reward">
              Reward LUNA
            </label>
            <input
              id="reward"
              inputMode="decimal"
              value={reward}
              onChange={(event) => setReward(event.target.value)}
              className="mt-1 h-11 w-full rounded-card border border-line bg-bg px-3 text-fg"
            />
            <label className="mt-3 block text-sm text-muted" htmlFor="fee">
              Team fee {desk.feeBps / 100}% ({desk.feeBps} bps)
            </label>
            <input
              id="fee"
              type="range"
              min={0}
              max={MAX_FEE_BPS}
              step={50}
              value={desk.feeBps}
              onChange={(event) =>
                setDesk((current) => ({ ...current, feeBps: Number(event.target.value) }))
              }
              className="mt-2 w-full accent-primary"
            />
            <label className="mt-3 block text-sm text-muted" htmlFor="rate">
              DeepState per LUNA
            </label>
            <input
              id="rate"
              type="number"
              min={1}
              max={1000000}
              value={desk.rate.toString()}
              onChange={(event) => {
                const next = Number(event.target.value);
                if (!Number.isFinite(next) || next < 1) return;
                setDesk((current) => ({ ...current, rate: BigInt(Math.floor(next)) }));
              }}
              className="mt-1 h-11 w-full rounded-card border border-line bg-bg px-3 text-fg"
            />
            <button
              type="button"
              className="mt-4 inline-flex h-11 w-full items-center justify-center rounded-card bg-primary px-4 text-sm font-medium text-primary-fg"
              onClick={() => {
                const parsed = parseUnits(reward);
                if (parsed === null) {
                  setDesk((current) => ({
                    ...current,
                    note: "Use a LUNA amount with up to 6 decimals.",
                  }));
                  return;
                }
                setDesk((current) => harvest(current, parsed));
              }}
            >
              Harvest and buy
            </button>
            <button
              type="button"
              className="mt-2 inline-flex h-11 w-full items-center justify-center rounded-card border border-line bg-surface-2 px-4 text-sm text-fg"
              onClick={() => {
                setAmounts({ alice: "750", bob: "250" });
                setReward("100");
                setDesk(runRound());
              }}
            >
              Run the 750 / 250 round
            </button>
            {desk.last ? (
              <p className="mt-3 text-sm text-fg">
                Last harvest: {formatUnits(desk.last.gross)} in, {formatUnits(desk.last.fee)} fee,{" "}
                {formatUnits(desk.last.deep)} DeepState bought.
              </p>
            ) : null}
          </section>
        </div>
      </section>

      {desk.note ? (
        <p className="rounded-card border border-line bg-surface-2 px-4 py-3 text-sm text-fg" role="status">
          {desk.note}
        </p>
      ) : null}

      <section className="rounded-card border border-line bg-surface p-4">
        <h2 className="font-serif text-2xl text-fg">Fee maths</h2>
        <p className="mt-2 max-w-3xl text-sm text-muted">
          fee = gross × fee_bps / 10_000, rounded down. The leftover uluna is the swap. At the
          current {desk.feeBps} bps, 100 LUNA of rewards becomes {formatUnits(example.fee)} LUNA
          for the treasury and {formatUnits(example.swap)} LUNA swapped, which buys{" "}
          {formatUnits(exampleDeep)} DeepState.
        </p>
        <p className="mt-3 text-sm text-muted">
          Shares split that DeepState. 3,000,000 shares and 1,000,000 shares against a 400 unit
          buy pay 300 and 100 exactly. The index is scaled by 10^18 so the split stays integral.
          Rewards already in the index are not given to a new depositor.
        </p>
      </section>

      <section className="rounded-card border border-line bg-surface p-4">
        <h2 className="font-serif text-2xl text-fg">Activity</h2>
        <ul className="mt-3 flex flex-col gap-2">
          {desk.log.map((line, index) => (
            <li key={`${desk.day}-${index}-${line}`} className="text-sm text-fg">
              {line}
            </li>
          ))}
        </ul>
      </section>

      <section className="flex flex-col gap-3">
        <MessageBlock
          title="Instantiate"
          body={instantiateMessage(desk.feeBps)}
          copied={copied === "init"}
          onCopy={() => copy("init", instantiateMessage(desk.feeBps))}
        />
        <MessageBlock
          title="Execute"
          body={EXECUTE_MESSAGES}
          copied={copied === "exec"}
          onCopy={() => copy("exec", EXECUTE_MESSAGES)}
        />
        <p className="text-sm text-muted">
          Attach uluna only on deposit. Withdraw burns shares and undelegates. After 21 days,
          withdraw_unbonded returns that LUNA. Harvest and claim take no funds. The chain contract
          is the CosmWasm crate; this desk only runs the same integers.
        </p>
      </section>
    </main>
  );
}

function Depositor({
  desk,
  person,
  amount,
  onAmount,
  onDeposit,
  onWithdraw,
  onClaim,
  onRelease,
}: {
  desk: Desk;
  person: Person;
  amount: string;
  onAmount: (value: string) => void;
  onDeposit: () => void;
  onWithdraw: () => void;
  onClaim: () => void;
  onRelease: () => void;
}) {
  const pending = personPending(desk, person);
  const waiting = person.unbondings.filter((entry) => entry.readyOn > desk.day);
  const ready = person.unbondings.filter((entry) => entry.readyOn <= desk.day);
  const waitingAmount = waiting.reduce((sum, entry) => sum + entry.amount, 0n);
  const readyAmount = ready.reduce((sum, entry) => sum + entry.amount, 0n);

  return (
    <section className="rounded-card border border-line bg-surface p-4">
      <div className="flex items-baseline justify-between gap-3">
        <h2 className="font-serif text-2xl text-fg">{person.name}</h2>
        <p className="text-sm text-muted">{formatUnits(person.shares)} shares</p>
      </div>
      <dl className="mt-3 grid grid-cols-2 gap-3">
        <Stat label="Staked" value={`${formatUnits(person.shares)} LUNA`} />
        <Stat label="Pending" value={`${formatUnits(pending)} DEEP`} />
        <Stat label="Wallet LUNA" value={formatUnits(person.luna)} />
        <Stat label="Wallet DEEP" value={formatUnits(person.deep)} />
      </dl>
      {person.unbondings.length > 0 ? (
        <p className="mt-3 text-sm text-muted">
          Unbonding {formatUnits(waitingAmount)} LUNA. Ready {formatUnits(readyAmount)} LUNA.
        </p>
      ) : null}
      <label className="mt-4 block text-sm text-muted" htmlFor={`${person.id}-amount`}>
        Amount in LUNA
      </label>
      <input
        id={`${person.id}-amount`}
        inputMode="decimal"
        value={amount}
        onChange={(event) => onAmount(event.target.value)}
        className="mt-1 h-11 w-full rounded-card border border-line bg-bg px-3 text-fg"
      />
      <div className="mt-3 grid grid-cols-2 gap-2">
        <button
          type="button"
          className="inline-flex h-11 items-center justify-center gap-2 rounded-card bg-primary px-3 text-sm font-medium text-primary-fg"
          onClick={onDeposit}
        >
          <ArrowDownToLine className="size-4" aria-hidden />
          Deposit
        </button>
        <button
          type="button"
          className="inline-flex h-11 items-center justify-center gap-2 rounded-card border border-line bg-surface-2 px-3 text-sm text-fg"
          onClick={onWithdraw}
        >
          <ArrowUpFromLine className="size-4" aria-hidden />
          Unbond
        </button>
        <button
          type="button"
          className="inline-flex h-11 items-center justify-center rounded-card border border-line px-3 text-sm text-fg disabled:opacity-40"
          onClick={onClaim}
          disabled={pending === 0n}
        >
          Claim
        </button>
        <button
          type="button"
          className="inline-flex h-11 items-center justify-center rounded-card border border-line px-3 text-sm text-fg disabled:opacity-40"
          onClick={onRelease}
          disabled={readyAmount === 0n}
        >
          Release
        </button>
      </div>
    </section>
  );
}

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div>
      <dt className="text-xs text-muted">{label}</dt>
      <dd className="mt-1 text-sm font-medium text-fg tabular-nums">{value}</dd>
    </div>
  );
}

function MessageBlock({
  title,
  body,
  copied,
  onCopy,
}: {
  title: string;
  body: string;
  copied: boolean;
  onCopy: () => void;
}) {
  return (
    <details className="rounded-card border border-line bg-surface p-4">
      <summary className="flex cursor-pointer list-none items-center justify-between gap-3">
        <span className="font-serif text-2xl text-fg">{title}</span>
        <span className="text-sm text-muted">Show</span>
      </summary>
      <div className="mt-3 flex justify-end">
        <button
          type="button"
          className="inline-flex h-11 items-center gap-2 rounded-card border border-line bg-surface-2 px-3 text-sm text-fg"
          onClick={onCopy}
        >
          {copied ? <Check className="size-4" /> : <Copy className="size-4" />}
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <pre className="mt-3 overflow-x-auto rounded-card bg-bg p-3 text-xs leading-relaxed text-fg">
        {body}
      </pre>
    </details>
  );
}
