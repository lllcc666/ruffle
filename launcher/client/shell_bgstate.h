#pragma once

// Pure background-state decision logic for multi-session memory saving.
// No Win32, window, or thread dependencies: the host drives PostMessageW
// and the unit tests drive fake posts through the same plan/record/ack
// cycle, so the state machine is fully testable offline.
//
// Model: each session has a desired mode (background or foreground) and a
// confirmed mode (the last state the runtime acknowledged via the
// WM_APP + 0x435 receipt). Transient knowledge that a message was sent
// (lastSent*) never moves confirmed; only an ack does. Memory priority
// follows the plan/ack results: foreground desired releases OS pressure
// immediately, background desired applies LOW only once the runtime
// confirms it actually entered background mode.

namespace shell_bgstate {

// 250ms reconcile tick * 12 retries = 3s of bounded retry effort.
inline constexpr int kBgReconcileMaxRetries = 12;

struct BgSessionInput {
    bool optBgCpuSave = false;
    int liveCount = 0;
    bool isActive = false;
    bool hasProcess = false;
    bool stopping = false;
};

constexpr bool ComputeWantBackground(const BgSessionInput& in) noexcept {
    return in.optBgCpuSave && in.liveCount >= 2 && !in.isActive && in.hasProcess && !in.stopping;
}

enum class BgMessageAction { None, SendWake, SendSuspend };
enum class BgPriorityAction { Keep, SetNormal, SetLow };

struct BgSyncState {
    bool desired = false;
    bool confirmed = false;
    bool lastSentValid = false;
    bool lastSentBg = false;
    bool memPriorityLow = false;
    int retryCount = 0;

    void Reset() noexcept { *this = BgSyncState{}; }

    bool NeedsReconcile() const noexcept {
        return (desired != confirmed || (lastSentValid && lastSentBg != desired)) &&
               retryCount < kBgReconcileMaxRetries;
    }
};

struct BgSyncPlan {
    BgMessageAction msg = BgMessageAction::None;
    BgPriorityAction prio = BgPriorityAction::Keep;
};

struct BgAckResult {
    bool confirmedChanged = false;
    BgPriorityAction prio = BgPriorityAction::Keep;
    bool needImmediateResend = false;
};

inline void CountRetry(BgSyncState& st) {
    if (st.retryCount < kBgReconcileMaxRetries) ++st.retryCount;
}

// Decide what (if anything) to send/apply for one session this call.
// wantBg is the freshly computed desired mode; hasValidChild gates the
// message (the caller re-checks PostMessageW's return value and reports
// it back through RecordBgPostResult); isRetryTick marks reconcile-timer
// driven calls, which are allowed to re-send an already-sent message.
inline BgSyncPlan PlanBgSync(BgSyncState& st, bool wantBg, bool hasValidChild, bool isRetryTick) {
    BgSyncPlan plan;
    if (wantBg != st.desired) {
        st.desired = wantBg;
        st.retryCount = 0;
    }
    if (!wantBg) {
        // Wake: release OS memory pressure immediately, receipt or not.
        if (st.memPriorityLow) plan.prio = BgPriorityAction::SetNormal;
        const bool sentWake = st.lastSentValid && !st.lastSentBg;
        const bool needWake = st.confirmed || (st.lastSentValid && st.lastSentBg);
        if (needWake && (!sentWake || (isRetryTick && st.retryCount < kBgReconcileMaxRetries))) {
            if (hasValidChild) plan.msg = BgMessageAction::SendWake;
            else if (isRetryTick) CountRetry(st);
        }
    } else {
        // Suspend: do not apply LOW until the runtime confirms background.
        if (st.confirmed) {
            if (!st.memPriorityLow) plan.prio = BgPriorityAction::SetLow;
        } else {
            const bool sentSuspend = st.lastSentValid && st.lastSentBg;
            if (!sentSuspend || (isRetryTick && st.retryCount < kBgReconcileMaxRetries)) {
                if (hasValidChild) plan.msg = BgMessageAction::SendSuspend;
                else if (isRetryTick) CountRetry(st);
            }
        }
    }
    return plan;
}

// Record the outcome of one PostMessageW attempt. Success only records
// what was sent (never confirms); failure never touches confirmed or
// lastSent* and spends one bounded retry so the timer resends later.
inline void RecordBgPostResult(BgSyncState& st, bool targetBg, bool postOk, bool isRetryTick) {
    if (postOk) {
        st.lastSentValid = true;
        st.lastSentBg = targetBg;
        if (isRetryTick) CountRetry(st);
    } else {
        CountRetry(st);
    }
}

// Fold one runtime receipt (ackedBg = lParam != 0) into the state.
// Aligned acks settle the retry budget and apply deferred priority;
// misaligned acks (fast 1->2->1 flips, late receipts) request an
// immediate corrective resend while NORMAL priority is restored at once
// for a foreground-desired session.
inline BgAckResult ApplyBgAck(BgSyncState& st, bool ackedBg) {
    BgAckResult res;
    res.confirmedChanged = (st.confirmed != ackedBg);
    st.confirmed = ackedBg;
    if (st.confirmed == st.desired) {
        st.retryCount = 0;
        st.lastSentValid = true;
        st.lastSentBg = ackedBg;
        if (st.desired && !st.memPriorityLow) res.prio = BgPriorityAction::SetLow;
        if (!st.desired && st.memPriorityLow) res.prio = BgPriorityAction::SetNormal;
    } else {
        if (!st.desired && st.memPriorityLow) res.prio = BgPriorityAction::SetNormal;
        if (st.retryCount < kBgReconcileMaxRetries) res.needImmediateResend = true;
    }
    return res;
}

} // namespace shell_bgstate
