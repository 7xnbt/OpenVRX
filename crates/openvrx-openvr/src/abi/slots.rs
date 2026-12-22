//! Which method is in which slot, for every version of every interface.

/// `interfaces.txt` explains itself.
const LIST: &str = include_str!("../../interfaces.txt");

/// Versions and methods of one interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Versions {
    /// The interface, without a number: `IVRSystem`.
    pub interface: &'static str,
    /// Its versions, oldest first, with their methods in order.
    pub versions: Vec<(u32, Vec<&'static str>)>,
}

/// Split `IVRSystem_022` into its two parts.
pub fn split(name: &str) -> Option<(&str, u32)> {
    let (interface, version) = name.rsplit_once('_')?;
    (version.len() == 3 && version.bytes().all(|b| b.is_ascii_digit())).then(|| (interface, version.parse().unwrap_or(0)))
}

/// The methods of a version such as `IVRSystem_022`.
pub fn methods(name: &str) -> Option<Vec<&'static str>> {
    let (interface, version) = split(name)?;
    let versions = of(interface)?.versions;
    versions.into_iter().find(|(v, _)| *v == version).map(|(_, methods)| methods)
}

/// Every version of an interface.
pub fn of(interface: &str) -> Option<Versions> {
    all().into_iter().find(|versions| versions.interface == interface)
}

/// Every interface.
pub fn all() -> Vec<Versions> {
    let mut found: Vec<Versions> = Vec::new();
    for line in LIST.lines().filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let Some(method) = line.strip_prefix("  ") else {
            match line.parse() {
                Err(_) => found.push(Versions { interface: line, versions: Vec::new() }),
                Ok(number) => {
                    let versions = &mut found.last_mut().expect("interfaces.txt has an interface first").versions;
                    // A version begins as the one before it.
                    let methods = versions.last().map(|(_, methods)| methods.clone()).unwrap_or_default();
                    versions.push((number, methods));
                }
            }
            continue;
        };
        let version = found.last_mut().and_then(|interface| interface.versions.last_mut());
        let methods = &mut version.expect("interfaces.txt has a version first").1;
        match method.split_once(' ') {
            None => methods.push(method),
            Some((change, name)) => {
                let slot: usize = change[1..].parse().expect("interfaces.txt has slots here");
                if change.starts_with('-') {
                    assert_eq!(methods.remove(slot), name, "interfaces.txt takes out something else than it says");
                } else {
                    methods.insert(slot, name);
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_have_the_number_of_methods_they_should() {
        // Counted in OpenVR's headers and in programs' bindings.
        for (name, count) in [
            ("IVRSystem_015", 44),
            ("IVRSystem_019", 47),
            ("IVRSystem_022", 46),
            ("IVRSystem_026", 51),
            ("IVRCompositor_020", 43),
            ("IVRCompositor_022", 46),
            ("IVRCompositor_027", 51),
            ("IVRCompositor_029", 53),
            ("IVROverlay_014", 75),
            ("IVROverlay_025", 79),
            ("IVROverlay_028", 82),
            ("IVROverlay_029", 84),
            ("IVRInput_004", 18),
            ("IVRInput_010", 32),
            ("IVRInput_011", 34),
            ("IVRApplications_007", 30),
            ("IVRChaperone_004", 9),
            ("IVRChaperoneSetup_006", 20),
            ("IVRSettings_003", 11),
            ("IVRRenderModels_006", 19),
            ("IVRClientCore_003", 7),
        ] {
            assert_eq!(methods(name).map(|m| m.len()), Some(count), "{name}");
        }
    }

    #[test]
    fn methods_are_where_programs_call_them() {
        for (name, slot, method) in [
            ("IVRCompositor_022", 2, "WaitGetPoses"),
            ("IVRCompositor_027", 5, "Submit"),
            ("IVRCompositor_028", 6, "SubmitWithArrayIndex"),
            ("IVRCompositor_029", 6, "Submit"),
            ("IVRCompositor_027", 7, "PostPresentHandoff"),
            ("IVRCompositor_029", 9, "PostPresentHandoff"),
            ("IVRSystem_022", 0, "GetRecommendedRenderTargetSize"),
            ("IVRSystem_021", 12, "ResetSeatedZeroPose"),
            ("IVRSystem_022", 45, "GetRuntimeVersion"),
            ("IVRSystem_026", 50, "SetSDKVersion"),
            ("IVRInput_010", 31, "GetBindingVariant"),
            ("IVROverlay_028", 2, "CreateSubviewOverlay"),
        ] {
            assert_eq!(methods(name).unwrap()[slot], method, "{name}[{slot}]");
        }
    }

    #[test]
    fn unknown_names_have_no_methods() {
        for name in ["", "IVRSystem", "IVRSystem_", "IVRSystem_22", "IVRSystem_999", "IVRSteamPrivate_003", "IVRSystem_02x", "_022"] {
            assert_eq!(methods(name), None, "{name}");
        }
        assert_eq!(all().iter().map(|v| v.versions.len()).sum::<usize>(), 118);
    }
}
