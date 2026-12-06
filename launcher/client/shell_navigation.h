#pragma once

#include <windows.h>
#include <WebView2.h>
#include <string_view>

// NavigateToString gives the page an about:blank origin, but its navigation
// event uses a data: URI. Permit exactly the host's first HTML navigation.
class ShellNavigationGuard {
public:
    enum class Decision { Allow, Reject, RejectInitial };
    enum class Completion { Initial, Other, QueryFailed };

    void Arm() { state_ = State::Armed; }
    void Abort() { state_ = State::Failed; }

    Decision Starting(ICoreWebView2NavigationStartingEventArgs* args) {
        if (state_ != State::Armed) return Decision::Reject;
        // Consume the permission even if a query fails or the URI is unexpected.
        state_ = State::Failed;
        UINT64 id = 0;
        BOOL userInitiated = TRUE, redirected = TRUE;
        LPWSTR raw = nullptr;
        const bool queried = args && SUCCEEDED(args->get_NavigationId(&id)) &&
            SUCCEEDED(args->get_IsUserInitiated(&userInitiated)) &&
            SUCCEEDED(args->get_IsRedirected(&redirected)) &&
            SUCCEEDED(args->get_Uri(&raw)) && raw;
        bool isHtmlData = false;
        if (queried) {
            constexpr std::wstring_view prefix = L"data:text/html";
            const std::wstring_view uri(raw);
            isHtmlData = uri.size() > prefix.size() &&
                _wcsnicmp(uri.data(), prefix.data(), prefix.size()) == 0 &&
                (uri[prefix.size()] == L';' || uri[prefix.size()] == L',');
        }
        if (raw) CoTaskMemFree(raw);
        if (!queried || userInitiated || redirected || !isHtmlData) return Decision::RejectInitial;
        id_ = id;
        state_ = State::Accepted;
        return Decision::Allow;
    }

    Completion ClassifyCompletion(ICoreWebView2NavigationCompletedEventArgs* args) const {
        if (state_ != State::Accepted) return Completion::Other;
        UINT64 id = 0;
        if (!args || FAILED(args->get_NavigationId(&id))) return Completion::QueryFailed;
        return id == id_ ? Completion::Initial : Completion::Other;
    }

    void Finish(bool success) { state_ = success ? State::Ready : State::Failed; }
    bool AllowsMessages() const { return state_ == State::Accepted || state_ == State::Ready; }

private:
    enum class State { Idle, Armed, Accepted, Ready, Failed };
    State state_ = State::Idle;
    UINT64 id_ = 0;
};
