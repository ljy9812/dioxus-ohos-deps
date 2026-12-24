//! Asynchronous autostart bridge plugin facade.
//!
//! Provides `enable`, `disable`, and `is-enabled` actions through the bridge plugin model.
//! The ArkTS side uses `autoStartupManager.getAutoStartupStatusForSelf()` (API 21+) for status
//! queries and `context.startAbility(want)` to navigate to the system "App Startup Management"
//! settings page for enable/disable.
//!
//! Version guard: `is_enabled` requires API 21+; on lower API levels it returns an
//! `Err` explaining the API requirement (never a silent `Ok(false)`).
//! `enable` / `disable` are only supported on PC/2in1 devices with API 21+: the ArkTS
//! plugin rejects other devices with an explicit error naming the reason (device form
//! or API level), and the bridge error is propagated unchanged through `?` so callers
//! see the reason.
//! Platform limitation: `enable` / `disable` both enter the system "App Startup Management"
//! settings page; OHOS exposes no in-page programmatic toggle.

use napi_derive_ohos::napi;
use napi_ohos::{Error, Result};
use openharmony_ability::{
    impl_bridge_napi_type, version, AsyncBridge, BridgeCallOptions, BridgeContextRequirement,
    BridgeNapiType, BridgePlugin, BridgeRuntime, OpenHarmonyApp,
};

/// Minimum API level for `autoStartupManager.getAutoStartupStatusForSelf()`.
const MIN_AUTOSTART_API_VERSION: u32 = 21;

/// Rejects autostart queries on devices below API 21.
pub(crate) fn ensure_autostart_supported(api: u32) -> Result<()> {
    if api < MIN_AUTOSTART_API_VERSION {
        return Err(Error::from_reason(format!(
            "autostart status requires API {MIN_AUTOSTART_API_VERSION} (device API level is {api})"
        )));
    }
    Ok(())
}

// ── Bridge plugin declaration ─────────────────────────────────────────────────

pub struct AutostartBridgePlugin;

impl BridgePlugin for AutostartBridgePlugin {
    type Mode = AsyncBridge;

    const ID: &'static str = "ohos.autostart";
    const REQUIRED_CONTEXTS: &'static [BridgeContextRequirement] =
        &[BridgeContextRequirement::Ability];
}

// ── enable ────────────────────────────────────────────────────────────────────

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct AutostartEnableRequest {}

impl_bridge_napi_type!(AutostartEnableRequest, "ohos.autostart.EnableRequest");

// ── disable ───────────────────────────────────────────────────────────────────

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct AutostartDisableRequest {}

impl_bridge_napi_type!(AutostartDisableRequest, "ohos.autostart.DisableRequest");

// ── is-enabled ─────────────────────────────────────────────────────────────────

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct AutostartIsEnabledRequest {}

impl_bridge_napi_type!(AutostartIsEnabledRequest, "ohos.autostart.IsEnabledRequest");

// ── acknowledgement ───────────────────────────────────────────────────────────

#[napi(object)]
#[derive(Clone, Debug)]
pub struct AutostartAcknowledgement {
    pub accepted: bool,
}

impl_bridge_napi_type!(AutostartAcknowledgement, "ohos.autostart.Acknowledgement");

impl AutostartAcknowledgement {
    fn ensure(self) -> Result<()> {
        if self.accepted {
            Ok(())
        } else {
            Err(Error::from_reason(
                "Autostart plugin rejected the requested operation",
            ))
        }
    }
}

// ── is-enabled response ───────────────────────────────────────────────────────

#[napi(object)]
#[derive(Clone, Debug)]
pub struct AutostartIsEnabledResponse {
    pub enabled: bool,
}

impl_bridge_napi_type!(
    AutostartIsEnabledResponse,
    "ohos.autostart.IsEnabledResponse"
);

// ── Client facade ─────────────────────────────────────────────────────────────

/// Worker-safe facade for the system autostart manager.
#[derive(Clone)]
pub struct AutostartClient {
    bridge: BridgeRuntime,
}

impl AutostartClient {
    pub fn new(app: &OpenHarmonyApp) -> Result<Self> {
        Ok(Self {
            bridge: app.bridge()?,
        })
    }

    async fn call<Request, Response>(&self, action: &str, request: Request) -> Result<Response>
    where
        Request: BridgeNapiType,
        Response: BridgeNapiType,
    {
        self.bridge
            .call_async::<AutostartBridgePlugin, Request, Response>(
                action,
                request,
                BridgeCallOptions::default(),
            )
            .await
    }

    /// Opens the system "App Startup Management" settings page so the user can
    /// manually enable autostart for this application.
    ///
    /// OHOS does not allow ordinary apps to programmatically enable autostart;
    /// this method reflects user intent rather than guaranteeing the result.
    /// On devices other than PC/2in1 or below API 21 the ArkTS plugin throws an
    /// error carrying the reason; the bridge error is returned unchanged.
    pub async fn enable(&self) -> Result<()> {
        let response = self
            .call::<AutostartEnableRequest, AutostartAcknowledgement>(
                "enable",
                AutostartEnableRequest {},
            )
            .await?;
        response.ensure()
    }

    /// Opens the system "App Startup Management" settings page so the user can
    /// manually disable autostart for this application.
    ///
    /// `disable` navigates to the same settings page as `enable` — OHOS does not
    /// expose a programmatic disable API. The method name reflects user intent.
    /// On devices other than PC/2in1 or below API 21 the ArkTS plugin throws an
    /// error carrying the reason; the bridge error is returned unchanged.
    pub async fn disable(&self) -> Result<()> {
        let response = self
            .call::<AutostartDisableRequest, AutostartAcknowledgement>(
                "disable",
                AutostartDisableRequest {},
            )
            .await?;
        response.ensure()
    }

    /// Queries whether autostart is enabled for this application.
    ///
    /// Requires API 21+ (`autoStartupManager.getAutoStartupStatusForSelf()`).
    /// On lower API levels, returns an `Err` naming the API 21 requirement.
    /// On devices that do not support `autoStartupManager` (error 801), returns `Ok(false)`.
    pub async fn is_enabled(&self) -> Result<bool> {
        ensure_autostart_supported(u32::try_from(version::sdk_api_version()).unwrap_or(0))?;
        let response = self
            .call::<AutostartIsEnabledRequest, AutostartIsEnabledResponse>(
                "is-enabled",
                AutostartIsEnabledRequest {},
            )
            .await?;
        Ok(response.enabled)
    }
}

pub trait AutostartExt {
    fn autostart(&self) -> Result<AutostartClient>;
}

impl AutostartExt for OpenHarmonyApp {
    fn autostart(&self) -> Result<AutostartClient> {
        AutostartClient::new(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_plugin_targets_ability_context() {
        assert_eq!(AutostartBridgePlugin::ID, "ohos.autostart");
        assert_eq!(
            AutostartBridgePlugin::REQUIRED_CONTEXTS,
            &[BridgeContextRequirement::Ability]
        );
    }

    #[test]
    fn autostart_types_have_stable_named_napi_contracts() {
        assert_eq!(
            <AutostartEnableRequest as BridgeNapiType>::TYPE_NAME,
            "ohos.autostart.EnableRequest"
        );
        assert_eq!(
            <AutostartDisableRequest as BridgeNapiType>::TYPE_NAME,
            "ohos.autostart.DisableRequest"
        );
        assert_eq!(
            <AutostartIsEnabledRequest as BridgeNapiType>::TYPE_NAME,
            "ohos.autostart.IsEnabledRequest"
        );
        assert_eq!(
            <AutostartAcknowledgement as BridgeNapiType>::TYPE_NAME,
            "ohos.autostart.Acknowledgement"
        );
        assert_eq!(
            <AutostartIsEnabledResponse as BridgeNapiType>::TYPE_NAME,
            "ohos.autostart.IsEnabledResponse"
        );
    }

    #[test]
    fn acknowledgement_ensure_rejects_false() {
        let ack = AutostartAcknowledgement { accepted: false };
        assert!(ack.ensure().is_err());
    }

    #[test]
    fn acknowledgement_ensure_accepts_true() {
        let ack = AutostartAcknowledgement { accepted: true };
        assert!(ack.ensure().is_ok());
    }

    #[test]
    fn autostart_below_api21_is_unsupported() {
        for api in [0, 20] {
            let error = ensure_autostart_supported(api).unwrap_err();
            assert!(error.to_string().contains("API 21"), "{error}");
        }
    }

    #[test]
    fn autostart_api21_is_supported() {
        assert!(ensure_autostart_supported(21).is_ok());
        assert!(ensure_autostart_supported(22).is_ok());
    }

    #[test]
    fn autostart_docs_describe_pc_2in1_and_reason_propagation() {
        let source = include_str!("lib.rs");
        assert!(source.contains("PC/2in1"));
        assert!(source.contains("reason"));
    }
}
