//! The `application/x-www-form-urlencoded` parser and the opaque
//! [`ExtraField`] type.
//!
//! [`parse_form`] is the single entry point. It percent-decodes the body, maps
//! known input names to the active profile's canonical schema fields, collects
//! unknown pairs as opaque extras, and validates everything, accumulating
//! per-field errors rather than failing on the first problem.
//! [`parse_wifi_form`] parses the fallback portal's Wi-Fi-only form under the
//! same rules and applies it to the stored record.
//!
//! # Reserved keys
//!
//! Field names beginning with an underscore (`_`) are reserved for
//! portal-internal use — for example the session nonce `_nonce` the HTTP layer
//! injects. The parser **silently ignores** every underscore-prefixed pair: it
//! is neither collected as an extra nor reported as an error. This deviates
//! from the feature-doc sketch and was adopted in the security review so the
//! portal can carry hidden state through the form without polluting the
//! validated config or the error list.
//!
//! # Never panics
//!
//! No input can panic the parser. Truncated escapes (`%4`), invalid escapes
//! (`%zz`), and escapes that decode to invalid UTF-8 all yield a single
//! body-level [`ValidationError::MalformedBody`] on [`Field::Form`]; the
//! offending pair is skipped. Over-long keys or values are bounded by fixed
//! decode buffers and reported as length errors. Every `heapless` push is
//! handled — there are no `unwrap`s on capacity.

use crate::identity::{is_device_id, is_target_token};
use crate::mqtt::{validate_client_id, CLIENT_ID_MAX_LEN};

#[cfg(test)]
use crate::provisioning::config::MAX_FIELD_ERRORS;
use crate::provisioning::config::{
    ProvisioningConfig, APP_KEY_HEX_LEN, DEVICE_NAME_MAX_LEN, EUI_HEX_LEN, EXTRA_FIELDS_MAX,
    EXTRA_KEY_MAX_LEN, EXTRA_VALUE_MAX_LEN, MQTT_HOST_MAX_LEN, MQTT_PASS_MAX_LEN,
    MQTT_USER_MAX_LEN, OTA_URL_MAX_LEN,
};
use crate::provisioning::error::{Field, FieldError, FieldErrors, ValidationError};
use crate::provisioning::identity::{IdentityRule, DDI_TOKEN_KEY};
use crate::provisioning::profile::{LoraFields, MqttFields, SchemaProfile};

/// Largest decoded value the parser will buffer (bytes).
///
/// Comfortably above [`OTA_URL_MAX_LEN`] so a too-long URL is reported as
/// [`ValidationError::TooLong`] rather than truncated; anything beyond this is
/// treated as a malformed/oversized pair.
const VALUE_DECODE_MAX: usize = 160;

/// Largest decoded key the parser will buffer (bytes).
///
/// The longest canonical key is 11 bytes (`mqtt_client`) and extra keys are
/// capped at [`EXTRA_KEY_MAX_LEN`]; 16 leaves headroom to detect over-long keys.
const KEY_DECODE_MAX: usize = 16;

/// The maximum number of canonical fields across all profiles (the
/// `WifiMqttDevice` count); the working `slots` buffer is sized to this.
const MAX_CANONICAL_FIELDS: usize = 8;

/// Experimental: API may change before 1.0.
///
/// An opaque host-defined key/value pair carried alongside the canonical
/// schema (the ADR 013 §4 extension mechanism).
///
/// The value is opaque and may be a secret (an API token, say), so it is
/// treated as one: the [`Debug`](core::fmt::Debug) impl shows the key but
/// redacts the value as `"<redacted>"`, and every `ExtraField` — including a
/// clone taken out of a
/// [`ProvisioningConfig`] — scrubs
/// its value on drop. Because of that `Drop` impl, the fields can be borrowed
/// or cloned but not moved out of the struct.
#[derive(Clone, PartialEq, Eq)]
pub struct ExtraField {
    /// The extra field's key (at most [`EXTRA_KEY_MAX_LEN`] bytes).
    pub key: heapless::String<EXTRA_KEY_MAX_LEN>,
    /// The extra field's value (at most [`EXTRA_VALUE_MAX_LEN`] bytes).
    pub value: heapless::String<EXTRA_VALUE_MAX_LEN>,
}

impl Drop for ExtraField {
    /// Scrubs the value (possibly a secret) before the memory is released;
    /// the key is not a secret and is left as-is.
    fn drop(&mut self) {
        crate::provisioning::secret::scrub(&mut self.value);
    }
}

impl core::fmt::Debug for ExtraField {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ExtraField")
            .field("key", &self.key.as_str())
            .field("value", &"<redacted>")
            .finish()
    }
}

/// Outcome of percent-decoding a single key or value.
enum Decoded<const N: usize> {
    /// Successfully decoded into a UTF-8 string within the buffer bound.
    Ok(heapless::String<N>),
    /// The escape sequence was malformed or decoded to invalid UTF-8.
    Malformed,
    /// The decoded byte length exceeded the buffer bound.
    Overflow,
}

/// Percent-decodes one `application/x-www-form-urlencoded` token into a bounded
/// string, treating `+` as a space and `%XX` as a byte.
fn percent_decode<const N: usize>(input: &str) -> Decoded<N> {
    let mut bytes: heapless::Vec<u8, N> = heapless::Vec::new();
    let raw = input.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        let decoded = match b {
            b'+' => {
                i += 1;
                b' '
            }
            b'%' => {
                if i + 2 >= raw.len() {
                    return Decoded::Malformed;
                }
                let hi = match hex_value(raw[i + 1]) {
                    Some(v) => v,
                    None => return Decoded::Malformed,
                };
                let lo = match hex_value(raw[i + 2]) {
                    Some(v) => v,
                    None => return Decoded::Malformed,
                };
                i += 3;
                (hi << 4) | lo
            }
            other => {
                i += 1;
                other
            }
        };
        if bytes.push(decoded).is_err() {
            return Decoded::Overflow;
        }
    }
    match core::str::from_utf8(&bytes) {
        Ok(s) => {
            let mut out: heapless::String<N> = heapless::String::new();
            if out.push_str(s).is_err() {
                return Decoded::Overflow;
            }
            Decoded::Ok(out)
        }
        Err(_) => Decoded::Malformed,
    }
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Working state for a single canonical field during accumulation.
#[derive(Default)]
struct Slot {
    /// `true` once the field's key has been seen at least once.
    seen: bool,
    /// The decoded value of the first occurrence (when not over-long).
    value: heapless::String<VALUE_DECODE_MAX>,
    /// `true` if the field appeared more than once.
    duplicate: bool,
    /// `true` if the first occurrence's value exceeded the decode buffer.
    overflowed: bool,
}

/// Returns the active profile's slot index for a key, or `None` if it is not a
/// canonical field of that profile.
fn canonical_index(profile: SchemaProfile, key: &str) -> Option<usize> {
    profile.fields().iter().position(|f| f.form_name() == key)
}

/// Returns `true` if `key` is a canonical field of the *other* profile but not
/// the active one.
fn is_cross_profile(profile: SchemaProfile, key: &str) -> bool {
    let other = match profile {
        SchemaProfile::LorawanFieldDevice => SchemaProfile::WifiMqttDevice,
        SchemaProfile::WifiMqttDevice => SchemaProfile::LorawanFieldDevice,
    };
    other.fields().iter().any(|f| f.form_name() == key)
}

/// Experimental: API may change before 1.0.
///
/// Parses an `application/x-www-form-urlencoded` provisioning submission under
/// `profile` with [`IdentityRule::Open`]; see [`parse_form_with`].
// `FieldErrors` is a heapless aggregate of per-field errors; in this `no_std`
// crate there is no allocator to box it, so the large `Err` variant is
// intentional (same rationale as the `clippy::large_enum_variant` allow on
// `LorawanResponse`). Only fires on 64-bit hosts; harmless on the 32-bit target.
#[allow(clippy::result_large_err)]
pub fn parse_form(body: &str, profile: SchemaProfile) -> Result<ProvisioningConfig, FieldErrors> {
    parse_form_with(body, profile, IdentityRule::Open)
}

/// Experimental: API may change before 1.0.
///
/// Parses an `application/x-www-form-urlencoded` provisioning submission under
/// `profile` and `identity`.
///
/// On success returns a fully validated [`ProvisioningConfig`] whose profile
/// matches `profile`. On failure returns the accumulated [`FieldErrors`]: at
/// most one error per canonical field of the active profile (up to eight for
/// `WifiMqttDevice`), one for the reserved `ddi_token` extra
/// ([`Field::DdiToken`]) plus at most one [`Field::Form`]-level error (the
/// first body-level problem wins), keeping the
/// [`MAX_FIELD_ERRORS`](crate::provisioning::MAX_FIELD_ERRORS) capacity exact.
///
/// A field canonical only to the *other* profile is rejected with a single
/// body-level [`ValidationError::UnexpectedForProfile`] rather than folded into
/// extras.
///
/// The extra `ddi_token` ([`DDI_TOKEN_KEY`]) is reserved: when present it must
/// be 32 to 64 lowercase hex characters ([`ValidationError::InvalidToken`],
/// also for a value past the extra-value cap, never a form-level error).
/// [`IdentityRule::Ddi`] binds the `WifiMqttDevice` profile only
/// ([`IdentityRule::applies_to`]): there the token is required, the device
/// name must be a device id ([`ValidationError::InvalidDeviceId`]),
/// `mqtt_user` must equal it and `mqtt_client` must be blank or equal it
/// ([`ValidationError::MustEqualDeviceName`]); a device name that already
/// failed its own checks suppresses the equality errors. A
/// `LorawanFieldDevice` form, which has no token input, runs as under `Open`.
///
/// See the [module docs](self) for the reserved-key and never-panics
/// guarantees.
// The large `Err` is intentional, as on `parse_form`.
#[allow(clippy::result_large_err)]
pub fn parse_form_with(
    body: &str,
    profile: SchemaProfile,
    identity: IdentityRule,
) -> Result<ProvisioningConfig, FieldErrors> {
    let fields = profile.fields();
    let mut slots: [Slot; MAX_CANONICAL_FIELDS] = Default::default();
    let mut extras: heapless::Vec<ExtraField, EXTRA_FIELDS_MAX> = heapless::Vec::new();
    let mut form_error: Option<ValidationError> = None;
    let mut token_too_long = false;

    for pair in body.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };

        let key = match percent_decode::<KEY_DECODE_MAX>(raw_key) {
            Decoded::Ok(k) => k,
            Decoded::Malformed | Decoded::Overflow => {
                set_form_error(&mut form_error, ValidationError::MalformedBody);
                continue;
            }
        };

        if key.starts_with('_') {
            continue;
        }

        let value = match percent_decode::<VALUE_DECODE_MAX>(raw_value) {
            Decoded::Ok(v) => Some(v),
            Decoded::Malformed => {
                set_form_error(&mut form_error, ValidationError::MalformedBody);
                continue;
            }
            Decoded::Overflow => None,
        };

        if let Some(idx) = canonical_index(profile, &key) {
            let slot = &mut slots[idx];
            if slot.seen {
                slot.duplicate = true;
                continue;
            }
            slot.seen = true;
            match value {
                Some(v) => {
                    let _ = slot.value.push_str(&v);
                }
                None => slot.overflowed = true,
            }
            continue;
        }

        if is_cross_profile(profile, &key) {
            set_form_error(&mut form_error, ValidationError::UnexpectedForProfile);
            continue;
        }

        // The reserved token extra reports its own length problem on
        // `Field::DdiToken` instead of a misleading form-level error.
        if key.as_str() == DDI_TOKEN_KEY {
            match value {
                Some(v) if v.len() <= EXTRA_VALUE_MAX_LEN => {
                    insert_extra(&mut extras, &mut form_error, &key, &v)
                }
                _ => token_too_long = true,
            }
            continue;
        }

        match value {
            Some(v) => insert_extra(&mut extras, &mut form_error, &key, &v),
            None => set_form_error(&mut form_error, ValidationError::MalformedBody),
        }
    }

    let mut errors: FieldErrors = heapless::Vec::new();

    let mut wifi_ssid: heapless::String<{ crate::wifi::SSID_MAX_LEN }> = heapless::String::new();
    let mut wifi_password: heapless::String<{ crate::wifi::PASSWORD_MAX_LEN }> =
        heapless::String::new();
    let mut ota_url: heapless::String<OTA_URL_MAX_LEN> = heapless::String::new();
    let mut device_name: heapless::String<DEVICE_NAME_MAX_LEN> = heapless::String::new();

    let mut dev_eui_hex: heapless::String<EUI_HEX_LEN> = heapless::String::new();
    let mut join_eui_hex: heapless::String<EUI_HEX_LEN> = heapless::String::new();
    let mut app_key_hex: heapless::String<APP_KEY_HEX_LEN> = heapless::String::new();

    let mut mqtt_host: heapless::String<MQTT_HOST_MAX_LEN> = heapless::String::new();
    let mut mqtt_port: u16 = 0;
    let mut mqtt_user: Option<heapless::String<MQTT_USER_MAX_LEN>> = None;
    let mut mqtt_pass: Option<heapless::String<MQTT_PASS_MAX_LEN>> = None;
    let mut mqtt_client: Option<heapless::String<CLIENT_ID_MAX_LEN>> = None;

    for (idx, field) in fields.iter().enumerate() {
        let slot = &slots[idx];
        match field {
            Field::WifiSsid => validate_wifi_ssid(slot, &mut wifi_ssid, &mut errors),
            Field::WifiPassword => validate_wifi_password(slot, &mut wifi_password, &mut errors),
            Field::DevEui => validate_eui(slot, Field::DevEui, &mut dev_eui_hex, &mut errors),
            Field::JoinEui => validate_eui(slot, Field::JoinEui, &mut join_eui_hex, &mut errors),
            Field::AppKey => validate_app_key(slot, &mut app_key_hex, &mut errors),
            Field::MqttUri => validate_mqtt_uri(slot, &mut mqtt_host, &mut mqtt_port, &mut errors),
            Field::MqttClient => validate_mqtt_client(slot, &mut mqtt_client, &mut errors),
            Field::OtaUrl => {
                validate_ota_url(slot, ota_url_required(profile), &mut ota_url, &mut errors)
            }
            Field::DeviceName => validate_device_name(slot, &mut device_name, &mut errors),
            // MqttPass is validated jointly with MqttUser below; DdiToken is an
            // extra, checked in `validate_identity`, never a canonical slot.
            Field::MqttUser | Field::MqttPass | Field::DdiToken | Field::Form => {}
        }
    }

    let lora = if profile == SchemaProfile::LorawanFieldDevice {
        Some(LoraFields {
            dev_eui_hex,
            join_eui_hex,
            app_key_hex,
        })
    } else {
        None
    };

    let mqtt = if profile == SchemaProfile::WifiMqttDevice {
        let user_idx = canonical_index(profile, Field::MqttUser.form_name())
            .expect("MqttUser is canonical to WifiMqttDevice");
        let pass_idx = canonical_index(profile, Field::MqttPass.form_name())
            .expect("MqttPass is canonical to WifiMqttDevice");
        validate_mqtt_auth(
            &slots[user_idx],
            &slots[pass_idx],
            &mut mqtt_user,
            &mut mqtt_pass,
            &mut errors,
        );
        Some(MqttFields {
            host: mqtt_host,
            port: mqtt_port,
            username: mqtt_user,
            password: mqtt_pass,
            client_id: mqtt_client,
        })
    } else {
        None
    };

    validate_identity(
        identity.applies_to(profile),
        &device_name,
        mqtt.as_ref(),
        &extras,
        token_too_long,
        &mut errors,
    );

    if let Some(error) = form_error {
        let _ = errors.push(FieldError {
            field: Field::Form,
            error,
        });
    }

    if errors.is_empty() {
        Ok(ProvisioningConfig {
            wifi_ssid,
            wifi_password,
            ota_url,
            device_name,
            lora,
            mqtt,
            extras,
        })
    } else {
        Err(errors)
    }
}

/// `true` when `field` already carries an error.
fn has_field_error(errors: &FieldErrors, field: Field) -> bool {
    errors.iter().any(|e| e.field == field)
}

/// The identity checks of [`parse_form_with`]: the reserved `ddi_token` extra
/// under every rule, and under [`IdentityRule::Ddi`] the device-id grammar and
/// the equality of the MQTT username and client id with the device name.
///
/// Runs after the per-field validators, so every error here lands on a field
/// that has none yet and the capacity proof of [`push_field_error`] holds.
fn validate_identity(
    ddi: bool,
    device_name: &str,
    mqtt: Option<&MqttFields>,
    extras: &[ExtraField],
    token_too_long: bool,
    errors: &mut FieldErrors,
) {
    let token = super::config::find_extra(extras, DDI_TOKEN_KEY);
    match token {
        _ if token_too_long => {
            push_field_error(errors, Field::DdiToken, ValidationError::InvalidToken)
        }
        Some("") => push_field_error(errors, Field::DdiToken, ValidationError::Empty),
        Some(t) if !is_target_token(t) => {
            push_field_error(errors, Field::DdiToken, ValidationError::InvalidToken)
        }
        Some(_) => {}
        None if ddi => push_field_error(errors, Field::DdiToken, ValidationError::Missing),
        None => {}
    }

    if !ddi || has_field_error(errors, Field::DeviceName) {
        return;
    }
    if !is_device_id(device_name) {
        push_field_error(errors, Field::DeviceName, ValidationError::InvalidDeviceId);
    }
    if let Some(mqtt) = mqtt {
        if !has_field_error(errors, Field::MqttUser) && mqtt.username() != Some(device_name) {
            push_field_error(
                errors,
                Field::MqttUser,
                ValidationError::MustEqualDeviceName,
            );
        }
        if !has_field_error(errors, Field::MqttClient)
            && mqtt.client_id().is_some_and(|id| id != device_name)
        {
            push_field_error(
                errors,
                Field::MqttClient,
                ValidationError::MustEqualDeviceName,
            );
        }
    }
}

/// Experimental: API may change before 1.0.
///
/// Parses the Wi-Fi-only submission of the fallback portal and applies it to
/// the `stored` record.
///
/// Only `wifi_ssid` and `wifi_pass` are accepted, validated exactly as in
/// [`parse_form`]; underscore-prefixed keys (the session nonce) are ignored.
/// Any other key, a canonical field of either profile or an extra, is rejected
/// with a single body-level [`ValidationError::UnexpectedForProfile`], so the
/// fallback form cannot change the MQTT broker, the OTA URL, the device name or
/// the extras.
///
/// On success returns a copy of `stored` with the new SSID and password; every
/// other field, the profile included, is the stored value.
// The large `Err` is intentional, as on `parse_form`.
#[allow(clippy::result_large_err)]
pub fn parse_wifi_form(
    body: &str,
    stored: &ProvisioningConfig,
) -> Result<ProvisioningConfig, FieldErrors> {
    let mut ssid_slot = Slot::default();
    let mut pass_slot = Slot::default();
    let mut form_error: Option<ValidationError> = None;

    for pair in body.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };

        let key = match percent_decode::<KEY_DECODE_MAX>(raw_key) {
            Decoded::Ok(k) => k,
            Decoded::Malformed | Decoded::Overflow => {
                set_form_error(&mut form_error, ValidationError::MalformedBody);
                continue;
            }
        };

        if key.starts_with('_') {
            continue;
        }

        let slot = if key == Field::WifiSsid.form_name() {
            &mut ssid_slot
        } else if key == Field::WifiPassword.form_name() {
            &mut pass_slot
        } else {
            set_form_error(&mut form_error, ValidationError::UnexpectedForProfile);
            continue;
        };

        let value = match percent_decode::<VALUE_DECODE_MAX>(raw_value) {
            Decoded::Ok(v) => Some(v),
            Decoded::Malformed => {
                set_form_error(&mut form_error, ValidationError::MalformedBody);
                continue;
            }
            Decoded::Overflow => None,
        };

        if slot.seen {
            slot.duplicate = true;
            continue;
        }
        slot.seen = true;
        match value {
            Some(v) => {
                let _ = slot.value.push_str(&v);
            }
            None => slot.overflowed = true,
        }
    }

    let mut errors: FieldErrors = heapless::Vec::new();
    let mut wifi_ssid: heapless::String<{ crate::wifi::SSID_MAX_LEN }> = heapless::String::new();
    let mut wifi_password: heapless::String<{ crate::wifi::PASSWORD_MAX_LEN }> =
        heapless::String::new();
    validate_wifi_ssid(&ssid_slot, &mut wifi_ssid, &mut errors);
    validate_wifi_password(&pass_slot, &mut wifi_password, &mut errors);
    if let Some(error) = form_error {
        let _ = errors.push(FieldError {
            field: Field::Form,
            error,
        });
    }

    if errors.is_empty() {
        let mut config = stored.clone();
        config.wifi_ssid = wifi_ssid;
        config.wifi_password = wifi_password;
        Ok(config)
    } else {
        Err(errors)
    }
}

/// Records the first body-level error; later ones are dropped so the
/// `Field::Form` slot collapses to a single entry.
fn set_form_error(slot: &mut Option<ValidationError>, error: ValidationError) {
    if slot.is_none() {
        *slot = Some(error);
    }
}

/// Inserts an extra field, folding empty-key, comma-in-key, duplicate-key and
/// capacity problems into a single body-level error.
fn insert_extra(
    extras: &mut heapless::Vec<ExtraField, EXTRA_FIELDS_MAX>,
    form_error: &mut Option<ValidationError>,
    key: &str,
    value: &str,
) {
    // The store joins extra names with commas, so a name with one (`%2C`
    // decodes to `,`) could never be erased reliably.
    if key.is_empty() || key.contains(',') {
        set_form_error(form_error, ValidationError::MalformedBody);
        return;
    }
    if extras.iter().any(|e| e.key == key) {
        set_form_error(form_error, ValidationError::Duplicate);
        return;
    }
    if key.len() > EXTRA_KEY_MAX_LEN || value.len() > EXTRA_VALUE_MAX_LEN {
        set_form_error(form_error, ValidationError::TooManyFields);
        return;
    }
    let mut field = ExtraField {
        key: heapless::String::new(),
        value: heapless::String::new(),
    };
    if field.key.push_str(key).is_err() || field.value.push_str(value).is_err() {
        set_form_error(form_error, ValidationError::TooManyFields);
        return;
    }
    if extras.push(field).is_err() {
        set_form_error(form_error, ValidationError::TooManyFields);
    }
}

/// Pushes a per-field error, ignoring capacity (the
/// [`MAX_FIELD_ERRORS`](crate::provisioning::MAX_FIELD_ERRORS) bound is proven
/// sufficient by construction: at most one error per canonical field of the
/// active profile — up to eight for `WifiMqttDevice` — plus one for the
/// reserved `ddi_token` extra plus one form-level error).
fn push_field_error(errors: &mut FieldErrors, field: Field, error: ValidationError) {
    let _ = errors.push(FieldError { field, error });
}

fn validate_wifi_ssid(
    slot: &Slot,
    out: &mut heapless::String<{ crate::wifi::SSID_MAX_LEN }>,
    errors: &mut FieldErrors,
) {
    if slot.duplicate {
        push_field_error(errors, Field::WifiSsid, ValidationError::Duplicate);
        return;
    }
    if !slot.seen {
        push_field_error(errors, Field::WifiSsid, ValidationError::Missing);
        return;
    }
    if slot.overflowed || slot.value.len() > crate::wifi::SSID_MAX_LEN {
        push_field_error(
            errors,
            Field::WifiSsid,
            ValidationError::TooLong {
                max: crate::wifi::SSID_MAX_LEN,
            },
        );
        return;
    }
    if crate::wifi::validate_ssid(&slot.value).is_err() {
        let err = if slot.value.is_empty() {
            ValidationError::Empty
        } else {
            ValidationError::TooLong {
                max: crate::wifi::SSID_MAX_LEN,
            }
        };
        push_field_error(errors, Field::WifiSsid, err);
        return;
    }
    let _ = out.push_str(&slot.value);
}

fn validate_wifi_password(
    slot: &Slot,
    out: &mut heapless::String<{ crate::wifi::PASSWORD_MAX_LEN }>,
    errors: &mut FieldErrors,
) {
    if slot.duplicate {
        push_field_error(errors, Field::WifiPassword, ValidationError::Duplicate);
        return;
    }
    if !slot.seen {
        push_field_error(errors, Field::WifiPassword, ValidationError::Missing);
        return;
    }
    if slot.overflowed || slot.value.len() > crate::wifi::PASSWORD_MAX_LEN {
        push_field_error(
            errors,
            Field::WifiPassword,
            ValidationError::TooLong {
                max: crate::wifi::PASSWORD_MAX_LEN,
            },
        );
        return;
    }
    // Empty is allowed (open network); a non-empty password must clear the
    // WPA2-Personal minimum, otherwise the STA association will fail at runtime.
    if !slot.value.is_empty() && slot.value.len() < crate::wifi::AP_PASSWORD_MIN_LEN {
        push_field_error(
            errors,
            Field::WifiPassword,
            ValidationError::TooShort {
                min: crate::wifi::AP_PASSWORD_MIN_LEN,
            },
        );
        return;
    }
    if crate::wifi::validate_password(&slot.value).is_err() {
        push_field_error(
            errors,
            Field::WifiPassword,
            ValidationError::TooLong {
                max: crate::wifi::PASSWORD_MAX_LEN,
            },
        );
        return;
    }
    let _ = out.push_str(&slot.value);
}

fn validate_eui(
    slot: &Slot,
    field: Field,
    out: &mut heapless::String<EUI_HEX_LEN>,
    errors: &mut FieldErrors,
) {
    validate_hex(slot, field, EUI_HEX_LEN, out, errors);
}

fn validate_app_key(
    slot: &Slot,
    out: &mut heapless::String<APP_KEY_HEX_LEN>,
    errors: &mut FieldErrors,
) {
    validate_hex(slot, Field::AppKey, APP_KEY_HEX_LEN, out, errors);
}

fn validate_hex<const N: usize>(
    slot: &Slot,
    field: Field,
    expected_len: usize,
    out: &mut heapless::String<N>,
    errors: &mut FieldErrors,
) {
    if slot.duplicate {
        push_field_error(errors, field, ValidationError::Duplicate);
        return;
    }
    if !slot.seen {
        push_field_error(errors, field, ValidationError::Missing);
        return;
    }
    if slot.value.is_empty() {
        push_field_error(errors, field, ValidationError::Empty);
        return;
    }
    if slot.overflowed
        || slot.value.len() != expected_len
        || !slot.value.bytes().all(|b| b.is_ascii_hexdigit())
    {
        push_field_error(errors, field, ValidationError::InvalidHex { expected_len });
        return;
    }
    let _ = out.push_str(&slot.value);
}

/// Whether `profile` requires an OTA update URL.
///
/// `LorawanFieldDevice` keeps OTA mandatory; for `WifiMqttDevice` it is optional
/// (ADR 014 amendment) and an absent or empty value is stored as `""`, meaning
/// "no OTA configured".
fn ota_url_required(profile: SchemaProfile) -> bool {
    match profile {
        SchemaProfile::LorawanFieldDevice => true,
        SchemaProfile::WifiMqttDevice => false,
    }
}

fn validate_ota_url(
    slot: &Slot,
    required: bool,
    out: &mut heapless::String<OTA_URL_MAX_LEN>,
    errors: &mut FieldErrors,
) {
    if slot.duplicate {
        push_field_error(errors, Field::OtaUrl, ValidationError::Duplicate);
        return;
    }
    if !slot.seen {
        if required {
            push_field_error(errors, Field::OtaUrl, ValidationError::Missing);
        }
        return;
    }
    if slot.value.is_empty() {
        if required {
            push_field_error(errors, Field::OtaUrl, ValidationError::Empty);
            return;
        }
        // An over-long value also leaves `value` empty; it must fall through
        // to the `TooLong` check rather than be accepted as "no OTA".
        if !slot.overflowed {
            return;
        }
    }
    if slot.overflowed || slot.value.len() > OTA_URL_MAX_LEN {
        push_field_error(
            errors,
            Field::OtaUrl,
            ValidationError::TooLong {
                max: OTA_URL_MAX_LEN,
            },
        );
        return;
    }
    if !is_valid_ota_url(&slot.value) {
        push_field_error(errors, Field::OtaUrl, ValidationError::InvalidUrl);
        return;
    }
    let _ = out.push_str(&slot.value);
}

/// Shallow OTA URL shape check.
///
/// Accepts only plain `http://` with a non-empty host, matching ADR 011's
/// plain-HTTP OTA scope. `https://` is deliberately rejected: the workspace OTA
/// client speaks plain HTTP only, so accepting a TLS scheme here would promise
/// a transport the downstream cannot honour.
fn is_valid_ota_url(url: &str) -> bool {
    const PREFIX: &str = "http://";
    match url.strip_prefix(PREFIX) {
        Some(rest) => {
            let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            !rest[..host_end].is_empty()
        }
        None => false,
    }
}

/// Validates the `mqtt_uri` form input, splitting it into host and port.
///
/// The accepted shape is `mqtt://{host}:{port}`: the scheme is locked to
/// `mqtt://` (mirroring `format_broker_url`'s single hard-coded scheme), the
/// host is non-empty, and the port is present, parses as a `u16`, and is
/// non-zero (mirroring `validate_broker_port`'s `!= 0` rule). Every shape,
/// scheme, host, and port failure maps to a single [`ValidationError::InvalidUrl`]
/// on [`Field::MqttUri`]; a port of `0` (rejected by the `!= 0` rule) and a
/// port of `65536` (rejected by `u16` parsing) are distinct failure paths that
/// both land here.
fn validate_mqtt_uri(
    slot: &Slot,
    host_out: &mut heapless::String<MQTT_HOST_MAX_LEN>,
    port_out: &mut u16,
    errors: &mut FieldErrors,
) {
    if slot.duplicate {
        push_field_error(errors, Field::MqttUri, ValidationError::Duplicate);
        return;
    }
    if !slot.seen {
        push_field_error(errors, Field::MqttUri, ValidationError::Missing);
        return;
    }
    if slot.value.is_empty() {
        push_field_error(errors, Field::MqttUri, ValidationError::Empty);
        return;
    }
    if slot.overflowed {
        push_field_error(errors, Field::MqttUri, ValidationError::InvalidUrl);
        return;
    }
    match parse_mqtt_uri(&slot.value) {
        Some((host, port)) if host.len() <= MQTT_HOST_MAX_LEN => {
            let _ = host_out.push_str(host);
            *port_out = port;
        }
        _ => push_field_error(errors, Field::MqttUri, ValidationError::InvalidUrl),
    }
}

/// Parses `mqtt://{host}:{port}` into a `(host, port)` pair.
///
/// Returns `None` for any scheme, host, or port problem: a wrong/absent scheme,
/// an empty host, a missing/empty port, a non-numeric or out-of-`u16`-range
/// port, or a zero port.
fn parse_mqtt_uri(uri: &str) -> Option<(&str, u16)> {
    const PREFIX: &str = "mqtt://";
    let rest = uri.strip_prefix(PREFIX)?;
    let (host, port_str) = rest.rsplit_once(':')?;
    if host.is_empty() || port_str.is_empty() {
        return None;
    }
    let port: u16 = port_str.parse().ok()?;
    if port == 0 {
        return None;
    }
    Some((host, port))
}

/// Validates the optional `mqtt_client` form input.
///
/// Blank or absent leaves the client ID `None` (the host derives one at boot).
/// A non-empty value must satisfy
/// [`validate_client_id`](crate::mqtt::validate_client_id),
/// i.e. be at most [`CLIENT_ID_MAX_LEN`] (23) bytes.
fn validate_mqtt_client(
    slot: &Slot,
    out: &mut Option<heapless::String<CLIENT_ID_MAX_LEN>>,
    errors: &mut FieldErrors,
) {
    if slot.duplicate {
        push_field_error(errors, Field::MqttClient, ValidationError::Duplicate);
        return;
    }
    if !slot.seen || slot.value.is_empty() {
        return;
    }
    if slot.overflowed || validate_client_id(&slot.value).is_err() {
        push_field_error(
            errors,
            Field::MqttClient,
            ValidationError::TooLong {
                max: CLIENT_ID_MAX_LEN,
            },
        );
        return;
    }
    let mut client: heapless::String<CLIENT_ID_MAX_LEN> = heapless::String::new();
    if client.push_str(&slot.value).is_err() {
        push_field_error(
            errors,
            Field::MqttClient,
            ValidationError::TooLong {
                max: CLIENT_ID_MAX_LEN,
            },
        );
        return;
    }
    *out = Some(client);
}

/// Validates the optional `mqtt_user` / `mqtt_pass` auth pair jointly.
///
/// Both absent or empty = anonymous (both stay `None`). A password without a
/// username is rejected as a field error on [`Field::MqttPass`]. A username
/// without a password is allowed (username-only broker ACLs).
fn validate_mqtt_auth(
    user_slot: &Slot,
    pass_slot: &Slot,
    user_out: &mut Option<heapless::String<MQTT_USER_MAX_LEN>>,
    pass_out: &mut Option<heapless::String<MQTT_PASS_MAX_LEN>>,
    errors: &mut FieldErrors,
) {
    if user_slot.duplicate {
        push_field_error(errors, Field::MqttUser, ValidationError::Duplicate);
    }
    if pass_slot.duplicate {
        push_field_error(errors, Field::MqttPass, ValidationError::Duplicate);
    }
    if user_slot.duplicate || pass_slot.duplicate {
        return;
    }

    let has_user = user_slot.seen && !user_slot.value.is_empty();
    let has_pass = pass_slot.seen && !pass_slot.value.is_empty();

    if has_user {
        if user_slot.overflowed || user_slot.value.len() > MQTT_USER_MAX_LEN {
            push_field_error(
                errors,
                Field::MqttUser,
                ValidationError::TooLong {
                    max: MQTT_USER_MAX_LEN,
                },
            );
        } else {
            let mut user: heapless::String<MQTT_USER_MAX_LEN> = heapless::String::new();
            if user.push_str(&user_slot.value).is_err() {
                push_field_error(
                    errors,
                    Field::MqttUser,
                    ValidationError::TooLong {
                        max: MQTT_USER_MAX_LEN,
                    },
                );
            } else {
                *user_out = Some(user);
            }
        }
    }

    if has_pass && !has_user {
        push_field_error(errors, Field::MqttPass, ValidationError::Missing);
        return;
    }

    if has_pass {
        if pass_slot.overflowed || pass_slot.value.len() > MQTT_PASS_MAX_LEN {
            push_field_error(
                errors,
                Field::MqttPass,
                ValidationError::TooLong {
                    max: MQTT_PASS_MAX_LEN,
                },
            );
        } else {
            let mut pass: heapless::String<MQTT_PASS_MAX_LEN> = heapless::String::new();
            if pass.push_str(&pass_slot.value).is_err() {
                push_field_error(
                    errors,
                    Field::MqttPass,
                    ValidationError::TooLong {
                        max: MQTT_PASS_MAX_LEN,
                    },
                );
            } else {
                *pass_out = Some(pass);
            }
        }
    }
}

fn validate_device_name(
    slot: &Slot,
    out: &mut heapless::String<DEVICE_NAME_MAX_LEN>,
    errors: &mut FieldErrors,
) {
    if slot.duplicate {
        push_field_error(errors, Field::DeviceName, ValidationError::Duplicate);
        return;
    }
    if !slot.seen {
        push_field_error(errors, Field::DeviceName, ValidationError::Missing);
        return;
    }
    if slot.value.is_empty() {
        push_field_error(errors, Field::DeviceName, ValidationError::Empty);
        return;
    }
    if slot.overflowed || slot.value.len() > DEVICE_NAME_MAX_LEN {
        push_field_error(
            errors,
            Field::DeviceName,
            ValidationError::TooLong {
                max: DEVICE_NAME_MAX_LEN,
            },
        );
        return;
    }
    let _ = out.push_str(&slot.value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use core::fmt::Write as _;

    extern crate std;

    use crate::test_support::test_psk;

    /// MQTT counterpart of [`test_psk`]; always differs from it.
    fn test_mqtt_psk() -> &'static str {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        use std::sync::OnceLock;

        static PSK: OnceLock<alloc::string::String> = OnceLock::new();
        PSK.get_or_init(|| {
            alloc::format!("{:016x}", {
                let mut hasher = RandomState::new().build_hasher();
                hasher.write_u8(0);
                !hasher.finish()
            })
        })
        .as_str()
    }

    // Test fixture values.
    const TEST_SSID: &str = "home-net";
    const TEST_DEV_EUI: &str = "0011223344556677";
    const TEST_JOIN_EUI: &str = "70B3D57ED005ABCD";
    const TEST_APP_KEY_HEX: &str = "00112233445566778899AABBCCDDEEFF";
    const TEST_URL: &str = "http://example.com/firmware.bin";
    const TEST_NAME: &str = "hive-01";

    // MQTT-profile fixtures.
    const TEST_MQTT_URI: &str = "mqtt://broker.local:1883";
    const TEST_MQTT_USER: &str = "sensor-svc";
    const TEST_MQTT_CLIENT: &str = "rgb-clock-01";

    const LORAWAN: SchemaProfile = SchemaProfile::LorawanFieldDevice;
    const WIFI_MQTT: SchemaProfile = SchemaProfile::WifiMqttDevice;

    /// Builds a fully valid LoRaWAN body with all seven canonical fields.
    fn valid_body() -> heapless::String<256> {
        let mut s = heapless::String::new();
        let psk = test_psk();
        let _ = core::write!(
            s,
            "wifi_ssid={TEST_SSID}&wifi_pass={psk}&dev_eui={TEST_DEV_EUI}\
             &join_eui={TEST_JOIN_EUI}&app_key={TEST_APP_KEY_HEX}&ota_url={TEST_URL}&dev_name={TEST_NAME}",
        );
        s
    }

    fn has_error(errors: &FieldErrors, field: Field, error: ValidationError) -> bool {
        errors.iter().any(|e| e.field == field && e.error == error)
    }

    #[test]
    fn valid_body_parses() {
        let cfg = parse_form(&valid_body(), LORAWAN).expect("valid body");
        assert_eq!(cfg.profile(), LORAWAN);
        assert_eq!(cfg.wifi_ssid(), TEST_SSID);
        assert_eq!(cfg.wifi_password(), test_psk());
        let lora = cfg.lora().expect("lora group");
        assert_eq!(lora.dev_eui_hex(), TEST_DEV_EUI);
        assert_eq!(lora.join_eui_hex(), TEST_JOIN_EUI);
        assert_eq!(lora.app_key_hex(), TEST_APP_KEY_HEX);
        assert_eq!(cfg.ota_url(), Some(TEST_URL));
        assert_eq!(cfg.device_name(), TEST_NAME);
        assert!(cfg.mqtt().is_none());
        assert!(cfg.extras().is_empty());
    }

    // ── Percent-decoding ────────────────────────────────────────────────

    #[test]
    fn plus_decodes_to_space() {
        let body = "wifi_ssid=my+net&wifi_pass=&dev_eui=0011223344556677\
                    &join_eui=0011223344556677&app_key=00112233445566778899AABBCCDDEEFF\
                    &ota_url=http://h/x&dev_name=a+b";
        let cfg = parse_form(body, LORAWAN).expect("valid");
        assert_eq!(cfg.wifi_ssid(), "my net");
        assert_eq!(cfg.device_name(), "a b");
    }

    #[test]
    fn percent_20_decodes_to_space() {
        let body = "wifi_ssid=my%20net&wifi_pass=&dev_eui=0011223344556677\
                    &join_eui=0011223344556677&app_key=00112233445566778899AABBCCDDEEFF\
                    &ota_url=http://h/x&dev_name=ok";
        let cfg = parse_form(body, LORAWAN).expect("valid");
        assert_eq!(cfg.wifi_ssid(), "my net");
    }

    #[test]
    fn multibyte_utf8_passes_through() {
        let body = "wifi_ssid=caf%C3%A9&wifi_pass=&dev_eui=0011223344556677\
                    &join_eui=0011223344556677&app_key=00112233445566778899AABBCCDDEEFF\
                    &ota_url=http://h/x&dev_name=ok";
        let cfg = parse_form(body, LORAWAN).expect("valid");
        assert_eq!(cfg.wifi_ssid(), "café");
    }

    #[test]
    fn invalid_escape_zz_is_malformed_body() {
        let body = "wifi_ssid=ab%zz&dev_name=x";
        let errors = parse_form(body, LORAWAN).expect_err("malformed");
        assert!(has_error(
            &errors,
            Field::Form,
            ValidationError::MalformedBody
        ));
    }

    #[test]
    fn truncated_escape_at_end_is_malformed_body() {
        let body = "wifi_ssid=ab%4&dev_name=x";
        let errors = parse_form(body, LORAWAN).expect_err("malformed");
        assert!(has_error(
            &errors,
            Field::Form,
            ValidationError::MalformedBody
        ));
    }

    #[test]
    fn escape_decoding_to_invalid_utf8_is_malformed_body() {
        let body = "wifi_ssid=%FF%FE&dev_name=x";
        let errors = parse_form(body, LORAWAN).expect_err("malformed");
        assert!(has_error(
            &errors,
            Field::Form,
            ValidationError::MalformedBody
        ));
    }

    #[test]
    fn at_most_one_form_error_even_with_many_bad_pairs() {
        let body = "a=%zz&b=%zz&c=%FF&wifi_ssid=ok";
        let errors = parse_form(body, LORAWAN).expect_err("errors");
        let form_count = errors.iter().filter(|e| e.field == Field::Form).count();
        assert_eq!(form_count, 1);
    }

    // ── Field boundary helper ───────────────────────────────────────────

    /// Builds a valid LoRaWAN body, overriding exactly one field's value.
    fn body_with(field: &str, value: &str) -> alloc::string::String {
        let defaults = [
            ("wifi_ssid", TEST_SSID),
            ("wifi_pass", test_psk()),
            ("dev_eui", TEST_DEV_EUI),
            ("join_eui", TEST_JOIN_EUI),
            ("app_key", TEST_APP_KEY_HEX),
            ("ota_url", TEST_URL),
            ("dev_name", TEST_NAME),
        ];
        build_body(&defaults, field, value)
    }

    /// Builds a valid `WifiMqttDevice` body, overriding exactly one field.
    fn mqtt_body_with(field: &str, value: &str) -> alloc::string::String {
        let defaults = [
            ("wifi_ssid", TEST_SSID),
            ("wifi_pass", test_psk()),
            ("mqtt_uri", TEST_MQTT_URI),
            ("mqtt_user", ""),
            ("mqtt_pass", ""),
            ("mqtt_client", ""),
            ("ota_url", TEST_URL),
            ("dev_name", TEST_NAME),
        ];
        build_body(&defaults, field, value)
    }

    fn build_body(defaults: &[(&str, &str)], field: &str, value: &str) -> alloc::string::String {
        let mut s = alloc::string::String::new();
        for (i, (k, v)) in defaults.iter().enumerate() {
            if i > 0 {
                s.push('&');
            }
            s.push_str(k);
            s.push('=');
            s.push_str(if *k == field { value } else { v });
        }
        s
    }

    // ── SSID boundary ───────────────────────────────────────────────────

    #[test]
    fn ssid_at_32_accepted_33_rejected() {
        let ssid32 = "a".repeat(32);
        assert!(parse_form(&body_with("wifi_ssid", &ssid32), LORAWAN).is_ok());
        let ssid33 = "a".repeat(33);
        let errors = parse_form(&body_with("wifi_ssid", &ssid33), LORAWAN).expect_err("too long");
        assert!(has_error(
            &errors,
            Field::WifiSsid,
            ValidationError::TooLong { max: 32 }
        ));
    }

    #[test]
    fn ssid_present_but_empty_is_empty_error() {
        let errors = parse_form(&body_with("wifi_ssid", ""), LORAWAN).expect_err("empty");
        assert!(has_error(&errors, Field::WifiSsid, ValidationError::Empty));
    }

    #[test]
    fn ssid_absent_is_missing() {
        let body = "wifi_pass=&dev_eui=0011223344556677&join_eui=0011223344556677\
                    &app_key=00112233445566778899AABBCCDDEEFF&ota_url=http://h/x&dev_name=ok";
        let errors = parse_form(body, LORAWAN).expect_err("missing");
        assert!(has_error(
            &errors,
            Field::WifiSsid,
            ValidationError::Missing
        ));
    }

    // ── Password boundary (empty allowed; max 64) ───────────────────────

    #[test]
    fn empty_password_is_allowed_for_open_networks() {
        let cfg = parse_form(&body_with("wifi_pass", ""), LORAWAN).expect("open net");
        assert_eq!(cfg.wifi_password(), "");
    }

    #[test]
    fn password_absent_is_missing() {
        let body = "wifi_ssid=home-net&dev_eui=0011223344556677&join_eui=0011223344556677\
                    &app_key=00112233445566778899AABBCCDDEEFF&ota_url=http://h/x&dev_name=ok";
        let errors = parse_form(body, LORAWAN).expect_err("missing");
        assert!(has_error(
            &errors,
            Field::WifiPassword,
            ValidationError::Missing
        ));
    }

    #[test]
    fn password_below_wpa2_minimum_is_rejected() {
        let pw7 = "p".repeat(7);
        let errors = parse_form(&body_with("wifi_pass", &pw7), LORAWAN).expect_err("too short");
        assert!(has_error(
            &errors,
            Field::WifiPassword,
            ValidationError::TooShort { min: 8 }
        ));
        let pw8 = "p".repeat(8);
        assert!(parse_form(&body_with("wifi_pass", &pw8), LORAWAN).is_ok());
    }

    #[test]
    fn password_at_64_accepted_65_rejected() {
        let pw64 = "p".repeat(64);
        assert!(parse_form(&body_with("wifi_pass", &pw64), LORAWAN).is_ok());
        let pw65 = "p".repeat(65);
        let errors = parse_form(&body_with("wifi_pass", &pw65), LORAWAN).expect_err("too long");
        assert!(has_error(
            &errors,
            Field::WifiPassword,
            ValidationError::TooLong { max: 64 }
        ));
    }

    // ── EUI / AppKey boundaries ─────────────────────────────────────────

    #[test]
    fn eui_15_and_17_rejected_16_accepted() {
        assert!(parse_form(&body_with("dev_eui", "0011223344556677"), LORAWAN).is_ok());
        let e15 = parse_form(&body_with("dev_eui", "001122334455667"), LORAWAN).expect_err("15");
        assert!(has_error(
            &e15,
            Field::DevEui,
            ValidationError::InvalidHex { expected_len: 16 }
        ));
        let e17 = parse_form(&body_with("dev_eui", "00112233445566778"), LORAWAN).expect_err("17");
        assert!(has_error(
            &e17,
            Field::DevEui,
            ValidationError::InvalidHex { expected_len: 16 }
        ));
    }

    #[test]
    fn app_key_31_and_33_rejected_32_accepted() {
        assert!(parse_form(&body_with("app_key", TEST_APP_KEY_HEX), LORAWAN).is_ok());
        let e31 = parse_form(&body_with("app_key", &"a".repeat(31)), LORAWAN).expect_err("31");
        assert!(has_error(
            &e31,
            Field::AppKey,
            ValidationError::InvalidHex { expected_len: 32 }
        ));
        let e33 = parse_form(&body_with("app_key", &"a".repeat(33)), LORAWAN).expect_err("33");
        assert!(has_error(
            &e33,
            Field::AppKey,
            ValidationError::InvalidHex { expected_len: 32 }
        ));
    }

    #[test]
    fn mixed_case_hex_accepted() {
        let cfg =
            parse_form(&body_with("dev_eui", "aAbBcCdD11223344"), LORAWAN).expect("mixed case");
        assert_eq!(cfg.lora().unwrap().dev_eui_hex(), "aAbBcCdD11223344");
    }

    #[test]
    fn non_hex_char_rejected() {
        let errors =
            parse_form(&body_with("join_eui", "GGGG223344556677"), LORAWAN).expect_err("non-hex");
        assert!(has_error(
            &errors,
            Field::JoinEui,
            ValidationError::InvalidHex { expected_len: 16 }
        ));
    }

    // ── URL shape ───────────────────────────────────────────────────────

    #[test]
    fn url_missing_scheme_rejected() {
        let errors =
            parse_form(&body_with("ota_url", "example.com/x"), LORAWAN).expect_err("no scheme");
        assert!(has_error(
            &errors,
            Field::OtaUrl,
            ValidationError::InvalidUrl
        ));
    }

    #[test]
    fn https_url_rejected_http_only() {
        let errors =
            parse_form(&body_with("ota_url", "https://example.com/x"), LORAWAN).expect_err("https");
        assert!(has_error(
            &errors,
            Field::OtaUrl,
            ValidationError::InvalidUrl
        ));
    }

    #[test]
    fn bare_http_no_host_rejected() {
        let errors = parse_form(&body_with("ota_url", "http://"), LORAWAN).expect_err("no host");
        assert!(has_error(
            &errors,
            Field::OtaUrl,
            ValidationError::InvalidUrl
        ));
    }

    #[test]
    fn url_at_128_accepted_129_rejected() {
        let host_len = 128 - "http://".len();
        let mut url128 = alloc::string::String::from("http://");
        for _ in 0..host_len {
            url128.push('h');
        }
        assert_eq!(url128.len(), 128);
        assert!(parse_form(&body_with("ota_url", &url128), LORAWAN).is_ok());
        let mut url129 = url128.clone();
        url129.push('h');
        let errors = parse_form(&body_with("ota_url", &url129), LORAWAN).expect_err("too long");
        assert!(has_error(
            &errors,
            Field::OtaUrl,
            ValidationError::TooLong { max: 128 }
        ));
    }

    // ── OTA URL optionality per profile ─────────────────────────────────

    /// Builds a valid `WifiMqttDevice` body with the `ota_url` pair omitted.
    fn mqtt_body_without_ota() -> alloc::string::String {
        let body = mqtt_body_with("ota_url", "");
        body.replace("&ota_url=", "")
    }

    #[test]
    fn wifi_mqtt_absent_ota_url_accepted_as_empty() {
        let body = mqtt_body_without_ota();
        assert!(!body.contains("ota_url"));
        let cfg = parse_form(&body, WIFI_MQTT).expect("ota_url is optional");
        assert_eq!(cfg.ota_url(), None);
    }

    #[test]
    fn wifi_mqtt_empty_ota_url_accepted_as_empty() {
        let cfg = parse_form(&mqtt_body_with("ota_url", ""), WIFI_MQTT).expect("empty ota_url");
        assert_eq!(cfg.ota_url(), None);
    }

    #[test]
    fn wifi_mqtt_valid_ota_url_kept() {
        let cfg = parse_form(&mqtt_body_with("ota_url", TEST_URL), WIFI_MQTT).expect("valid");
        assert_eq!(cfg.ota_url(), Some(TEST_URL));
    }

    #[test]
    fn wifi_mqtt_invalid_non_empty_ota_url_still_rejected() {
        for bad in [
            "example.com/x",
            "https://example.com/x",
            "http://",
            "ftp://h/x",
        ] {
            let errors =
                parse_form(&mqtt_body_with("ota_url", bad), WIFI_MQTT).expect_err("invalid url");
            assert!(
                has_error(&errors, Field::OtaUrl, ValidationError::InvalidUrl),
                "{bad} should be InvalidUrl"
            );
        }
    }

    #[test]
    fn wifi_mqtt_too_long_ota_url_still_rejected() {
        let mut url129 = alloc::string::String::from("http://");
        while url129.len() < 129 {
            url129.push('h');
        }
        let errors = parse_form(&mqtt_body_with("ota_url", &url129), WIFI_MQTT).expect_err("129");
        assert!(has_error(
            &errors,
            Field::OtaUrl,
            ValidationError::TooLong { max: 128 }
        ));
    }

    #[test]
    fn wifi_mqtt_oversized_ota_url_not_accepted_as_empty() {
        // Exceeds the decode buffer, so the slot overflows with an empty value.
        let mut huge = alloc::string::String::from("http://");
        while huge.len() <= VALUE_DECODE_MAX {
            huge.push('h');
        }
        let errors = parse_form(&mqtt_body_with("ota_url", &huge), WIFI_MQTT).expect_err("huge");
        assert!(has_error(
            &errors,
            Field::OtaUrl,
            ValidationError::TooLong { max: 128 }
        ));
    }

    #[test]
    fn wifi_mqtt_duplicate_ota_url_still_rejected() {
        let body = alloc::format!("{}&ota_url=http://h/y", mqtt_body_with("ota_url", ""));
        let errors = parse_form(&body, WIFI_MQTT).expect_err("duplicate");
        assert!(has_error(
            &errors,
            Field::OtaUrl,
            ValidationError::Duplicate
        ));
    }

    #[test]
    fn lorawan_ota_url_still_required() {
        let errors = parse_form(&body_with("ota_url", ""), LORAWAN).expect_err("empty");
        assert!(has_error(&errors, Field::OtaUrl, ValidationError::Empty));

        let body = body_with("ota_url", "").replace("&ota_url=", "");
        assert!(!body.contains("ota_url"));
        let errors = parse_form(&body, LORAWAN).expect_err("missing");
        assert!(has_error(&errors, Field::OtaUrl, ValidationError::Missing));
    }

    // ── Device name ─────────────────────────────────────────────────────

    #[test]
    fn dev_name_at_24_accepted_25_rejected() {
        assert!(parse_form(&body_with("dev_name", &"n".repeat(24)), LORAWAN).is_ok());
        let errors =
            parse_form(&body_with("dev_name", &"n".repeat(25)), LORAWAN).expect_err("too long");
        assert!(has_error(
            &errors,
            Field::DeviceName,
            ValidationError::TooLong { max: 24 }
        ));
    }

    // ── Error accumulation ──────────────────────────────────────────────

    #[test]
    fn multiple_bad_fields_accumulate() {
        let body = "wifi_ssid=&wifi_pass=&dev_eui=zz&join_eui=0011223344556677\
                    &app_key=short&ota_url=ftp://x&dev_name=ok";
        let errors = parse_form(body, LORAWAN).expect_err("multiple");
        assert!(has_error(&errors, Field::WifiSsid, ValidationError::Empty));
        assert!(has_error(
            &errors,
            Field::DevEui,
            ValidationError::InvalidHex { expected_len: 16 }
        ));
        assert!(has_error(
            &errors,
            Field::AppKey,
            ValidationError::InvalidHex { expected_len: 32 }
        ));
        assert!(has_error(
            &errors,
            Field::OtaUrl,
            ValidationError::InvalidUrl
        ));
    }

    // ── Extras ──────────────────────────────────────────────────────────

    #[test]
    fn extras_captured_in_order() {
        let mut body = valid_body().to_string();
        body.push_str("&battery=88&zone=north");
        let cfg = parse_form(&body, LORAWAN).expect("valid with extras");
        let extras = cfg.extras();
        assert_eq!(extras.len(), 2);
        assert_eq!(extras[0].key.as_str(), "battery");
        assert_eq!(extras[0].value.as_str(), "88");
        assert_eq!(extras[1].key.as_str(), "zone");
        assert_eq!(extras[1].value.as_str(), "north");
    }

    #[test]
    fn extras_overflow_is_single_form_too_many_fields() {
        let mut body = valid_body().to_string();
        for i in 0..(EXTRA_FIELDS_MAX + 3) {
            body.push_str(&alloc::format!("&x{i}=v"));
        }
        let errors = parse_form(&body, LORAWAN).expect_err("overflow");
        let too_many = errors
            .iter()
            .filter(|e| e.field == Field::Form && e.error == ValidationError::TooManyFields)
            .count();
        assert_eq!(too_many, 1);
        let form_count = errors.iter().filter(|e| e.field == Field::Form).count();
        assert_eq!(form_count, 1);
    }

    /// `%2C` decodes to a comma, which the store's comma-joined index cannot
    /// hold; the name is refused before anything is stored.
    #[test]
    fn extra_key_with_a_comma_is_malformed_body() {
        let mut body = valid_body().to_string();
        body.push_str("&room%2Cfloor=attic");
        let errors = parse_form(&body, LORAWAN).expect_err("comma in an extra key");
        assert!(errors
            .iter()
            .any(|e| e.field == Field::Form && e.error == ValidationError::MalformedBody));
    }

    #[test]
    fn empty_extra_key_is_single_form_malformed_body() {
        let mut body = valid_body().to_string();
        body.push_str("&=foo");
        let errors = parse_form(&body, LORAWAN).expect_err("empty extra key");
        let malformed = errors
            .iter()
            .filter(|e| e.field == Field::Form && e.error == ValidationError::MalformedBody)
            .count();
        assert_eq!(malformed, 1);
    }

    #[test]
    fn underscore_prefixed_keys_ignored() {
        let mut body = valid_body().to_string();
        body.push_str("&_nonce=abc123&_csrf=deadbeef");
        let cfg = parse_form(&body, LORAWAN).expect("valid; reserved keys ignored");
        assert!(cfg.extras().is_empty());
    }

    // ── Duplicates ──────────────────────────────────────────────────────

    #[test]
    fn duplicate_canonical_key_is_duplicate_on_that_field() {
        let mut body = valid_body().to_string();
        body.push_str("&wifi_ssid=other");
        let errors = parse_form(&body, LORAWAN).expect_err("dup");
        assert!(has_error(
            &errors,
            Field::WifiSsid,
            ValidationError::Duplicate
        ));
    }

    #[test]
    fn duplicate_extra_key_is_single_form_duplicate() {
        let mut body = valid_body().to_string();
        body.push_str("&zone=north&zone=south");
        let errors = parse_form(&body, LORAWAN).expect_err("dup extra");
        let dups = errors
            .iter()
            .filter(|e| e.field == Field::Form && e.error == ValidationError::Duplicate)
            .count();
        assert_eq!(dups, 1);
    }

    // ── Fuzz-ish robustness ─────────────────────────────────────────────

    #[test]
    fn four_kb_of_junk_does_not_panic() {
        let junk = "%&=+%zz&==&%C3%28&".repeat(256);
        assert!(junk.len() >= 4096);
        let _ = parse_form(&junk, LORAWAN);
        let _ = parse_form(&junk, WIFI_MQTT);
    }

    #[test]
    fn one_hundred_distinct_keys_returns_err_without_panic() {
        let mut body = alloc::string::String::new();
        for i in 0..100 {
            if i > 0 {
                body.push('&');
            }
            body.push_str(&alloc::format!("k{i}=v{i}"));
        }
        assert!(parse_form(&body, LORAWAN).is_err());
        assert!(parse_form(&body, WIFI_MQTT).is_err());
    }

    // ── WifiMqttDevice: valid round-trip ────────────────────────────────

    #[test]
    fn mqtt_valid_body_parses_anonymous() {
        let cfg = parse_form(&mqtt_body_with("mqtt_uri", TEST_MQTT_URI), WIFI_MQTT).expect("valid");
        assert_eq!(cfg.profile(), WIFI_MQTT);
        assert!(cfg.lora().is_none());
        let mqtt = cfg.mqtt().expect("mqtt group");
        assert_eq!(mqtt.host(), "broker.local");
        assert_eq!(mqtt.port(), 1883);
        assert_eq!(mqtt.username(), None);
        assert_eq!(mqtt.password(), None);
        assert_eq!(mqtt.client_id(), None);
    }

    // ── mqtt_uri shape boundaries ───────────────────────────────────────

    #[test]
    fn mqtt_uri_valid_host_port() {
        let cfg = parse_form(&mqtt_body_with("mqtt_uri", "mqtt://h:1883"), WIFI_MQTT).expect("ok");
        let mqtt = cfg.mqtt().unwrap();
        assert_eq!(mqtt.host(), "h");
        assert_eq!(mqtt.port(), 1883);
    }

    #[test]
    fn mqtt_uri_port_zero_rejected_by_validator() {
        let errors =
            parse_form(&mqtt_body_with("mqtt_uri", "mqtt://h:0"), WIFI_MQTT).expect_err("port 0");
        assert!(has_error(
            &errors,
            Field::MqttUri,
            ValidationError::InvalidUrl
        ));
    }

    #[test]
    fn mqtt_uri_port_65536_fails_u16_parse() {
        let errors = parse_form(&mqtt_body_with("mqtt_uri", "mqtt://h:65536"), WIFI_MQTT)
            .expect_err("port 65536");
        assert!(has_error(
            &errors,
            Field::MqttUri,
            ValidationError::InvalidUrl
        ));
    }

    #[test]
    fn mqtt_uri_port_missing_rejected() {
        let errors =
            parse_form(&mqtt_body_with("mqtt_uri", "mqtt://h"), WIFI_MQTT).expect_err("no port");
        assert!(has_error(
            &errors,
            Field::MqttUri,
            ValidationError::InvalidUrl
        ));
    }

    #[test]
    fn mqtt_uri_host_empty_rejected() {
        let errors = parse_form(&mqtt_body_with("mqtt_uri", "mqtt://:1883"), WIFI_MQTT)
            .expect_err("no host");
        assert!(has_error(
            &errors,
            Field::MqttUri,
            ValidationError::InvalidUrl
        ));
    }

    #[test]
    fn mqtt_uri_wrong_scheme_rejected() {
        let errors = parse_form(&mqtt_body_with("mqtt_uri", "tcp://h:1883"), WIFI_MQTT)
            .expect_err("wrong scheme");
        assert!(has_error(
            &errors,
            Field::MqttUri,
            ValidationError::InvalidUrl
        ));
    }

    #[test]
    fn mqtt_uri_https_style_scheme_rejected() {
        let errors = parse_form(&mqtt_body_with("mqtt_uri", "https://h:1883"), WIFI_MQTT)
            .expect_err("https scheme");
        assert!(has_error(
            &errors,
            Field::MqttUri,
            ValidationError::InvalidUrl
        ));
    }

    #[test]
    fn mqtt_uri_missing_is_missing() {
        let body = "wifi_ssid=home-net&wifi_pass=open-sesame&mqtt_user=&mqtt_pass=\
                    &mqtt_client=&ota_url=http://h/x&dev_name=ok";
        let errors = parse_form(body, WIFI_MQTT).expect_err("missing uri");
        assert!(has_error(&errors, Field::MqttUri, ValidationError::Missing));
    }

    // ── Auth-pair rules ─────────────────────────────────────────────────

    #[test]
    fn auth_both_present_accepted() {
        let mut body = mqtt_body_with("mqtt_user", TEST_MQTT_USER);
        body = body.replace(
            "mqtt_pass=",
            &alloc::format!("mqtt_pass={}", test_mqtt_psk()),
        );
        let cfg = parse_form(&body, WIFI_MQTT).expect("auth");
        let mqtt = cfg.mqtt().unwrap();
        assert_eq!(mqtt.username(), Some(TEST_MQTT_USER));
        assert_eq!(mqtt.password(), Some(test_mqtt_psk()));
    }

    #[test]
    fn auth_both_absent_is_anonymous() {
        let cfg = parse_form(&mqtt_body_with("mqtt_uri", TEST_MQTT_URI), WIFI_MQTT).expect("anon");
        let mqtt = cfg.mqtt().unwrap();
        assert_eq!(mqtt.username(), None);
        assert_eq!(mqtt.password(), None);
    }

    #[test]
    fn auth_password_without_user_rejected_on_mqtt_pass() {
        let body = mqtt_body_with("mqtt_pass", test_mqtt_psk());
        let errors = parse_form(&body, WIFI_MQTT).expect_err("pass without user");
        assert!(has_error(
            &errors,
            Field::MqttPass,
            ValidationError::Missing
        ));
    }

    #[test]
    fn auth_user_without_password_accepted() {
        let cfg =
            parse_form(&mqtt_body_with("mqtt_user", TEST_MQTT_USER), WIFI_MQTT).expect("user only");
        let mqtt = cfg.mqtt().unwrap();
        assert_eq!(mqtt.username(), Some(TEST_MQTT_USER));
        assert_eq!(mqtt.password(), None);
    }

    // ── Client-ID boundaries ────────────────────────────────────────────

    #[test]
    fn client_id_blank_is_none() {
        let cfg = parse_form(&mqtt_body_with("mqtt_client", ""), WIFI_MQTT).expect("blank client");
        assert_eq!(cfg.mqtt().unwrap().client_id(), None);
    }

    #[test]
    fn client_id_at_23_accepted() {
        let id23 = "c".repeat(23);
        let cfg =
            parse_form(&mqtt_body_with("mqtt_client", &id23), WIFI_MQTT).expect("23-byte client");
        assert_eq!(cfg.mqtt().unwrap().client_id(), Some(id23.as_str()));
    }

    #[test]
    fn client_id_at_24_rejected() {
        let id24 = "c".repeat(24);
        let errors =
            parse_form(&mqtt_body_with("mqtt_client", &id24), WIFI_MQTT).expect_err("24-byte");
        assert!(has_error(
            &errors,
            Field::MqttClient,
            ValidationError::TooLong {
                max: CLIENT_ID_MAX_LEN
            }
        ));
    }

    #[test]
    fn client_id_named_value_round_trips() {
        let cfg = parse_form(&mqtt_body_with("mqtt_client", TEST_MQTT_CLIENT), WIFI_MQTT)
            .expect("named client");
        assert_eq!(cfg.mqtt().unwrap().client_id(), Some(TEST_MQTT_CLIENT));
    }

    // ── Cross-profile rejection ─────────────────────────────────────────

    #[test]
    fn lora_field_posted_to_mqtt_profile_is_single_form_unexpected() {
        let mut body = mqtt_body_with("mqtt_uri", TEST_MQTT_URI);
        body.push_str("&dev_eui=0011223344556677");
        let errors = parse_form(&body, WIFI_MQTT).expect_err("cross-profile");
        assert!(has_error(
            &errors,
            Field::Form,
            ValidationError::UnexpectedForProfile
        ));
        let form_count = errors.iter().filter(|e| e.field == Field::Form).count();
        assert_eq!(form_count, 1);
        assert!(errors.len() <= MAX_FIELD_ERRORS);
        assert!(!has_error(&errors, Field::DevEui, ValidationError::Missing));
        assert!(cfg_has_no_dev_eui_extra(&body));
    }

    fn cfg_has_no_dev_eui_extra(body: &str) -> bool {
        match parse_form(body, WIFI_MQTT) {
            Ok(cfg) => !cfg.extras().iter().any(|e| e.key.as_str() == "dev_eui"),
            Err(_) => true,
        }
    }

    #[test]
    fn mqtt_field_posted_to_lora_profile_is_single_form_unexpected() {
        let mut body = valid_body().to_string();
        body.push_str("&mqtt_uri=mqtt://h:1883");
        let errors = parse_form(&body, LORAWAN).expect_err("cross-profile");
        assert!(has_error(
            &errors,
            Field::Form,
            ValidationError::UnexpectedForProfile
        ));
        let form_count = errors.iter().filter(|e| e.field == Field::Form).count();
        assert_eq!(form_count, 1);
    }

    #[test]
    fn cross_profile_field_first_body_error_wins() {
        let mut body = mqtt_body_with("mqtt_uri", TEST_MQTT_URI);
        body.push_str("&dev_eui=0011223344556677&app_key=00112233445566778899AABBCCDDEEFF");
        let errors = parse_form(&body, WIFI_MQTT).expect_err("two cross-profile");
        let form_count = errors.iter().filter(|e| e.field == Field::Form).count();
        assert_eq!(form_count, 1);
        assert!(has_error(
            &errors,
            Field::Form,
            ValidationError::UnexpectedForProfile
        ));
    }

    // ── MQTT error accumulation ─────────────────────────────────────────

    #[test]
    fn multiple_bad_mqtt_fields_accumulate() {
        let body = "wifi_ssid=&wifi_pass=&mqtt_uri=tcp://h:1883&mqtt_user=&mqtt_pass=secretpw\
                    &mqtt_client=ccccccccccccccccccccccccc&ota_url=ftp://x&dev_name=";
        let errors = parse_form(body, WIFI_MQTT).expect_err("multiple");
        assert!(has_error(&errors, Field::WifiSsid, ValidationError::Empty));
        assert!(has_error(
            &errors,
            Field::MqttUri,
            ValidationError::InvalidUrl
        ));
        assert!(has_error(
            &errors,
            Field::MqttPass,
            ValidationError::Missing
        ));
        assert!(has_error(
            &errors,
            Field::MqttClient,
            ValidationError::TooLong {
                max: CLIENT_ID_MAX_LEN
            }
        ));
        assert!(has_error(
            &errors,
            Field::OtaUrl,
            ValidationError::InvalidUrl
        ));
        assert!(has_error(
            &errors,
            Field::DeviceName,
            ValidationError::Empty
        ));
        assert!(errors.len() <= MAX_FIELD_ERRORS);
    }

    #[test]
    fn all_eight_mqtt_fields_invalid_plus_cross_profile_fits_nine_cap() {
        let id24 = "c".repeat(24);
        let mut body = alloc::string::String::new();
        let _ = core::write!(
            body,
            "wifi_ssid=&wifi_pass=p&mqtt_uri=tcp://h&mqtt_user={}&mqtt_pass=secretpw\
             &mqtt_client={id24}&ota_url=nope&dev_name=&dev_eui=0011223344556677",
            "u".repeat(MQTT_USER_MAX_LEN + 1),
        );
        let errors = parse_form(&body, WIFI_MQTT).expect_err("all bad");
        assert!(errors.len() <= MAX_FIELD_ERRORS);
        let form_count = errors.iter().filter(|e| e.field == Field::Form).count();
        assert_eq!(form_count, 1);
    }

    // ── MQTT Debug redaction ────────────────────────────────────────────

    #[test]
    fn mqtt_debug_redacts_password_keeps_user() {
        let mut body = mqtt_body_with("mqtt_user", TEST_MQTT_USER);
        body = body.replace(
            "mqtt_pass=",
            &alloc::format!("mqtt_pass={}", test_mqtt_psk()),
        );
        let cfg = parse_form(&body, WIFI_MQTT).expect("auth");
        let rendered = alloc::format!("{cfg:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains(test_mqtt_psk()));
        assert!(!rendered.contains(test_psk()));
        assert!(rendered.contains(TEST_MQTT_USER));
        assert!(rendered.contains("broker.local"));
    }

    // ── Wi-Fi-only fallback form ────────────────────────────────────────

    /// A stored `WifiMqttDevice` record with broker auth, a client ID and an
    /// extra, so the fallback tests can check that none of it changes.
    fn stored_wifi_mqtt() -> ProvisioningConfig {
        let mut body = mqtt_body_with("mqtt_user", TEST_MQTT_USER);
        body = body.replace(
            "mqtt_pass=",
            &alloc::format!("mqtt_pass={}", test_mqtt_psk()),
        );
        body = body.replace(
            "mqtt_client=",
            &alloc::format!("mqtt_client={TEST_MQTT_CLIENT}"),
        );
        body.push_str("&room=kitchen");
        parse_form(&body, WIFI_MQTT).expect("stored record")
    }

    #[test]
    fn wifi_form_replaces_only_the_wifi_fields() {
        let stored = stored_wifi_mqtt();
        let body = alloc::format!(
            "_nonce=0a1b2c3d&wifi_ssid=new+net&wifi_pass={}",
            test_mqtt_psk()
        );
        let cfg = parse_wifi_form(&body, &stored).expect("valid");
        assert_eq!(cfg.wifi_ssid(), "new net");
        assert_eq!(cfg.wifi_password(), test_mqtt_psk());
        assert_eq!(cfg.profile(), WIFI_MQTT);
        assert_eq!(cfg.mqtt(), stored.mqtt());
        assert_eq!(cfg.ota_url(), stored.ota_url());
        assert_eq!(cfg.device_name(), stored.device_name());
        assert_eq!(cfg.extras(), stored.extras());
        assert_eq!(stored.wifi_ssid(), TEST_SSID);
        assert_eq!(stored.wifi_password(), test_psk());
    }

    #[test]
    fn wifi_form_accepts_an_open_network() {
        let stored = stored_wifi_mqtt();
        let cfg = parse_wifi_form("wifi_ssid=cafe&wifi_pass=", &stored).expect("open");
        assert_eq!(cfg.wifi_password(), "");
    }

    #[test]
    fn wifi_form_rejects_every_other_field() {
        let stored = stored_wifi_mqtt();
        let psk = test_mqtt_psk();
        for extra in [
            "mqtt_uri=mqtt://other.local:1883",
            "mqtt_user=other",
            "ota_url=http://other.local/fw.bin",
            "dev_name=other",
            "dev_eui=0011223344556677",
            "room=hall",
        ] {
            let body = alloc::format!("wifi_ssid=net&wifi_pass={psk}&{extra}");
            let errors = parse_wifi_form(&body, &stored).expect_err(extra);
            assert!(
                has_error(&errors, Field::Form, ValidationError::UnexpectedForProfile),
                "{extra}"
            );
        }
    }

    #[test]
    fn wifi_form_validates_like_the_full_form() {
        let stored = stored_wifi_mqtt();
        let psk = test_mqtt_psk();

        let errors = parse_wifi_form("wifi_ssid=net", &stored).expect_err("no password");
        assert!(has_error(
            &errors,
            Field::WifiPassword,
            ValidationError::Missing
        ));

        let errors =
            parse_wifi_form("wifi_ssid=net&wifi_pass=short", &stored).expect_err("short password");
        assert!(has_error(
            &errors,
            Field::WifiPassword,
            ValidationError::TooShort { min: 8 }
        ));

        let body = alloc::format!("wifi_ssid=&wifi_pass={psk}");
        let errors = parse_wifi_form(&body, &stored).expect_err("empty ssid");
        assert!(has_error(&errors, Field::WifiSsid, ValidationError::Empty));

        let body = alloc::format!("wifi_ssid=a&wifi_ssid=b&wifi_pass={psk}");
        let errors = parse_wifi_form(&body, &stored).expect_err("duplicate");
        assert!(has_error(
            &errors,
            Field::WifiSsid,
            ValidationError::Duplicate
        ));

        let body = alloc::format!("wifi_ssid=ab%zz&wifi_pass={psk}");
        let errors = parse_wifi_form(&body, &stored).expect_err("malformed");
        assert!(has_error(
            &errors,
            Field::Form,
            ValidationError::MalformedBody
        ));
    }

    // ── Identity rule (fleet DDI profile §2) ────────────────────────────

    const DDI: IdentityRule = IdentityRule::Ddi;
    const OPEN: IdentityRule = IdentityRule::Open;

    use crate::test_support::test_token;

    /// A `WifiMqttDevice` body that satisfies `IdentityRule::Ddi`: the device
    /// name is a device id, `mqtt_user` equals it, `mqtt_client` is blank and
    /// the token is present; `field` overrides one value.
    fn ddi_body_with(field: &str, value: &str) -> alloc::string::String {
        let defaults = [
            ("wifi_ssid", TEST_SSID),
            ("wifi_pass", test_psk()),
            ("mqtt_uri", TEST_MQTT_URI),
            ("mqtt_user", TEST_NAME),
            ("mqtt_pass", ""),
            ("mqtt_client", ""),
            ("ota_url", TEST_URL),
            ("dev_name", TEST_NAME),
            ("ddi_token", test_token()),
        ];
        build_body(&defaults, field, value)
    }

    fn ddi_errors(field: &str, value: &str) -> FieldErrors {
        parse_form_with(&ddi_body_with(field, value), WIFI_MQTT, DDI).expect_err("refused")
    }

    #[test]
    fn ddi_rule_accepts_the_prefilled_identity_and_keeps_the_token() {
        let cfg = parse_form_with(&ddi_body_with("", ""), WIFI_MQTT, DDI).expect("valid");
        assert_eq!(cfg.device_name(), TEST_NAME);
        let mqtt = cfg.mqtt().expect("mqtt group");
        assert_eq!(mqtt.username(), Some(TEST_NAME));
        assert_eq!(mqtt.client_id(), None);
        assert_eq!(cfg.extras().len(), 1);
        assert_eq!(cfg.extras()[0].key.as_str(), DDI_TOKEN_KEY);
        assert_eq!(cfg.ddi_token(), Ok(Some(test_token())));
        assert!(!alloc::format!("{cfg:?}").contains(test_token()));
    }

    #[test]
    fn ddi_rule_accepts_a_client_id_equal_to_the_device_name() {
        let cfg =
            parse_form_with(&ddi_body_with("mqtt_client", TEST_NAME), WIFI_MQTT, DDI).expect("ok");
        assert_eq!(cfg.mqtt().unwrap().client_id(), Some(TEST_NAME));
    }

    #[test]
    fn ddi_rule_requires_the_token() {
        let body = mqtt_body_with("mqtt_user", TEST_NAME);
        let errors = parse_form_with(&body, WIFI_MQTT, DDI).expect_err("no token");
        assert!(has_error(
            &errors,
            Field::DdiToken,
            ValidationError::Missing
        ));
        assert_eq!(errors.len(), 1, "{errors:?}");

        let errors = ddi_errors("ddi_token", "");
        assert!(has_error(&errors, Field::DdiToken, ValidationError::Empty));
    }

    #[test]
    fn a_malformed_token_is_refused_under_both_rules_and_never_echoed() {
        let upper = test_token().to_ascii_uppercase();
        let short = &test_token()[..31];
        let long = "a".repeat(65);
        for bad in [
            upper.as_str(),
            short,
            long.as_str(),
            "not hex at all, 32 characters!!",
        ] {
            for rule in [DDI, OPEN] {
                let errors = parse_form_with(&ddi_body_with("ddi_token", bad), WIFI_MQTT, rule)
                    .expect_err("refused");
                assert!(
                    has_error(&errors, Field::DdiToken, ValidationError::InvalidToken),
                    "{rule:?} {bad:?}: {errors:?}"
                );
                assert!(
                    !errors.iter().any(|e| e.field == Field::Form),
                    "a token problem is never a form-level error: {errors:?}"
                );
                assert!(!alloc::format!("{errors:?}").contains(bad));
            }
        }
    }

    #[test]
    fn open_rule_is_the_old_contract_plus_the_reserved_token_check() {
        let body = mqtt_body_with("", "");
        let open = parse_form_with(&body, WIFI_MQTT, OPEN).expect("free identity");
        assert_eq!(open.ddi_token(), Ok(None));
        assert_eq!(parse_form(&body, WIFI_MQTT), Ok(open));

        let free = ddi_body_with("mqtt_user", "someone-else");
        let cfg = parse_form_with(&free, WIFI_MQTT, OPEN).expect("open: no equality rule");
        assert_eq!(cfg.mqtt().unwrap().username(), Some("someone-else"));
        assert_eq!(cfg.ddi_token(), Ok(Some(test_token())));

        let named = ddi_body_with("dev_name", "Any Name");
        assert!(parse_form_with(&named, WIFI_MQTT, OPEN).is_ok());
    }

    #[test]
    fn ddi_rule_refuses_a_device_name_that_is_not_a_device_id() {
        for name in ["Hive_01", "ab", "-hive", "hive 01", "é-01"] {
            let errors = ddi_errors("dev_name", name);
            assert!(
                has_error(&errors, Field::DeviceName, ValidationError::InvalidDeviceId),
                "{name:?}: {errors:?}"
            );
        }
        // Beyond the device-name cap the length error wins, once.
        let errors = ddi_errors("dev_name", &"a".repeat(25));
        assert!(has_error(
            &errors,
            Field::DeviceName,
            ValidationError::TooLong {
                max: DEVICE_NAME_MAX_LEN
            }
        ));
        assert_eq!(
            errors
                .iter()
                .filter(|e| e.field == Field::DeviceName)
                .count(),
            1
        );
    }

    #[test]
    fn ddi_rule_requires_mqtt_user_to_equal_the_device_name() {
        for user in ["", "other", "HIVE-01"] {
            let errors = ddi_errors("mqtt_user", user);
            assert!(
                has_error(
                    &errors,
                    Field::MqttUser,
                    ValidationError::MustEqualDeviceName
                ),
                "{user:?}: {errors:?}"
            );
            assert_eq!(errors.len(), 1, "{errors:?}");
        }
    }

    #[test]
    fn ddi_rule_refuses_a_client_id_other_than_the_device_name() {
        let errors = ddi_errors("mqtt_client", "hive-02");
        assert!(has_error(
            &errors,
            Field::MqttClient,
            ValidationError::MustEqualDeviceName
        ));
        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    #[test]
    fn a_device_name_error_suppresses_the_equality_errors() {
        let mut body = ddi_body_with("dev_name", "");
        body.push_str("&mqtt_client=hive-02");
        let errors = parse_form_with(&body, WIFI_MQTT, DDI).expect_err("empty name");
        assert!(has_error(
            &errors,
            Field::DeviceName,
            ValidationError::Empty
        ));
        assert!(!errors
            .iter()
            .any(|e| e.error == ValidationError::MustEqualDeviceName));
    }

    #[test]
    fn ddi_rule_does_not_bind_a_lorawan_form() {
        // The LoRaWAN form has no token input and its device no DDI path, so
        // `Ddi` must not make it unsubmittable: no token, any device name.
        let cfg = parse_form_with(&valid_body(), LORAWAN, DDI).expect("lorawan under ddi");
        assert_eq!(cfg.ddi_token(), Ok(None));
        parse_form_with(&body_with("dev_name", "Hive"), LORAWAN, DDI)
            .expect("a free-form name on lorawan under ddi");

        // A token that is present is still validated, as under `Open`.
        let mut body = valid_body().to_string();
        body.push_str("&ddi_token=");
        body.push_str(test_token());
        let cfg = parse_form_with(&body, LORAWAN, DDI).expect("lorawan with a token");
        assert_eq!(cfg.ddi_token(), Ok(Some(test_token())));
        let mut bad = valid_body().to_string();
        bad.push_str("&ddi_token=NOT-HEX");
        let errors = parse_form_with(&bad, LORAWAN, DDI).expect_err("bad token");
        assert!(has_error(
            &errors,
            Field::DdiToken,
            ValidationError::InvalidToken
        ));
    }

    #[test]
    fn ddi_identity_mismatch_is_reported_with_another_mqtt_error() {
        let mut body = ddi_body_with("mqtt_user", "other");
        body = body.replacen("mqtt_uri=", "mqtt_uri=nope", 1);
        let errors = parse_form_with(&body, WIFI_MQTT, DDI).expect_err("two errors");
        assert!(errors.iter().any(|e| e.field == Field::MqttUri));
        assert!(has_error(
            &errors,
            Field::MqttUser,
            ValidationError::MustEqualDeviceName
        ));
    }

    #[test]
    fn ddi_rule_errors_stay_within_the_capacity() {
        let psk = test_psk();
        let long = "a".repeat(65);
        let mut body = alloc::format!(
            "wifi_ssid=&wifi_pass=short&mqtt_uri=nope&mqtt_user=&mqtt_pass={psk}\
             &mqtt_client=hive-02&ota_url=ftp://x&dev_name=Bad%20Name&ddi_token={long}"
        );
        for i in 0..(EXTRA_FIELDS_MAX + 2) {
            body.push_str(&alloc::format!("&x{i}=v"));
        }
        let errors = parse_form_with(&body, WIFI_MQTT, DDI).expect_err("everything wrong");
        assert!(errors.len() <= MAX_FIELD_ERRORS);
        assert!(has_error(
            &errors,
            Field::DdiToken,
            ValidationError::InvalidToken
        ));
        assert!(has_error(
            &errors,
            Field::DeviceName,
            ValidationError::InvalidDeviceId
        ));
        assert!(has_error(
            &errors,
            Field::Form,
            ValidationError::TooManyFields
        ));
        assert!(!alloc::format!("{errors:?}").contains(&long));
    }
}
