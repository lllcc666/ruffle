#pragma once

// WASAPI per-process mute for managed game windows: only the active
// window keeps sound, every other managed PID is muted. Pure COM
// session enumeration matched by process id; every failure path is a
// silent no-op (no audio device, no permission, dead process).
// Callers run this on the STA main thread (CoInitializeEx APARTMENT).

#include <windows.h>
#include <mmdeviceapi.h>
#include <audiopolicy.h>

#include <algorithm>
#include <vector>

namespace shell_audio {

inline void SyncManagedProcessAudioMute(const std::vector<DWORD>& managedPids, DWORD activePid, bool muteBackground) {
    if (managedPids.empty()) return;
    IMMDeviceEnumerator* enumerator = nullptr;
    if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL,
                                 __uuidof(IMMDeviceEnumerator), reinterpret_cast<void**>(&enumerator))) || !enumerator) {
        return;
    }
    IMMDeviceCollection* collection = nullptr;
    if (SUCCEEDED(enumerator->EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, &collection)) && collection) {
        UINT deviceCount = 0;
        if (SUCCEEDED(collection->GetCount(&deviceCount))) {
            for (UINT d = 0; d < deviceCount; ++d) {
                IMMDevice* device = nullptr;
                if (FAILED(collection->Item(d, &device)) || !device) continue;
                IAudioSessionManager2* manager = nullptr;
                if (SUCCEEDED(device->Activate(__uuidof(IAudioSessionManager2), CLSCTX_ALL, nullptr,
                                             reinterpret_cast<void**>(&manager))) && manager) {
                    IAudioSessionEnumerator* sessions = nullptr;
                    if (SUCCEEDED(manager->GetSessionEnumerator(&sessions)) && sessions) {
                        int sessionCount = 0;
                        if (SUCCEEDED(sessions->GetCount(&sessionCount))) {
                            for (int s = 0; s < sessionCount; ++s) {
                                IAudioSessionControl* control = nullptr;
                                if (FAILED(sessions->GetSession(s, &control)) || !control) continue;
                                IAudioSessionControl2* control2 = nullptr;
                                if (SUCCEEDED(control->QueryInterface(__uuidof(IAudioSessionControl2),
                                                                  reinterpret_cast<void**>(&control2))) && control2) {
                                    DWORD pid = 0;
                                    if (SUCCEEDED(control2->GetProcessId(&pid)) && pid != 0 &&
                                        std::find(managedPids.begin(), managedPids.end(), pid) != managedPids.end()) {
                                        ISimpleAudioVolume* volume = nullptr;
                                        if (SUCCEEDED(control2->QueryInterface(__uuidof(ISimpleAudioVolume),
                                                                          reinterpret_cast<void**>(&volume))) && volume) {
                                            volume->SetMute((muteBackground && pid != activePid) ? TRUE : FALSE, nullptr);
                                            volume->Release();
                                        }
                                    }
                                    control2->Release();
                                }
                                control->Release();
                            }
                        }
                        sessions->Release();
                    }
                    manager->Release();
                }
                device->Release();
            }
        }
        collection->Release();
    }
    enumerator->Release();
}

}  // namespace shell_audio

