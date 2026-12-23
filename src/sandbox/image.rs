use serde::Serialize;

/// Capabilities of a platform-managed sandbox image. This is the single source
/// of truth for both the runtime spec and the guidance injected into Skills.
/// Bash is built into every image, so it is intentionally not listed here.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct SandboxCapabilities {
    /// Linux base distribution, e.g. "Ubuntu 24.04".
    pub linux: &'static str,
    /// Package manager available to the agent: "apt" or "dnf".
    pub package_manager: &'static str,
    /// Privilege prefix needed for package installation, e.g. "sudo -n".
    pub install_prefix: &'static str,
    /// Python major.minor version, e.g. "3.14".
    pub python: Option<&'static str>,
    /// Node.js major.minor version, e.g. "24".
    pub node: Option<&'static str>,
    /// Notable preinstalled pip/Python packages.
    pub pip_packages: &'static [&'static str],
    /// Notable preinstalled pnpm/npm packages.
    pub pnpm_packages: &'static [&'static str],
    /// Preinstalled shell utilities.
    pub tools: &'static [&'static str],
}

impl SandboxCapabilities {
    /// Human-readable summary used in the runtime guidance sent to models.
    pub fn description(&self) -> String {
        let mut parts = vec![format!(
            "{} with {} package manager (install with {} {} install)",
            self.linux, self.package_manager, self.install_prefix, self.package_manager
        )];
        match self.python {
            Some(version) => parts.push(format!(
                "Python {version} with pip and uv (prefer uv for packages); preinstalled pip packages: {}",
                join_or_none(self.pip_packages)
            )),
            None => parts.push("no Python/pip/uv".to_string()),
        }
        match self.node {
            Some(version) => parts.push(format!(
                "Node.js {version} with npm/pnpm/yarn (prefer pnpm for packages); preinstalled npm packages: {}",
                join_or_none(self.pnpm_packages)
            )),
            None => parts.push("no Node.js/npm/pnpm".to_string()),
        }
        if !self.tools.is_empty() {
            parts.push(format!("shell tools: {}", self.tools.join(", ")));
        }
        parts.join("; ")
    }
}

fn join_or_none(items: &[&str]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join(", ")
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SandboxImage {
    pub name: &'static str,
    pub guest_home_dir: &'static str,
    pub capabilities: SandboxCapabilities,
}

/// The single platform sandbox image. Ubuntu 24.04 with Python 3.14,
/// Node.js 24, common developer tools and passwordless sudo.
pub const SANDBOX_IMAGE: SandboxImage = SandboxImage {
    name: "cimg/python:3.14-node",
    guest_home_dir: "/home/circleci",
    capabilities: SandboxCapabilities {
        linux: "Ubuntu 24.04",
        package_manager: "apt",
        install_prefix: "sudo -n",
        python: Some("3.14"),
        node: Some("24"),
        pip_packages: &["pip", "pipenv", "poetry", "uv", "wheel"],
        pnpm_packages: &["npm", "pnpm", "yarn", "corepack"],
        tools: &[
            "coreutils",
            "curl",
            "wget",
            "git",
            "git-lfs",
            "jq",
            "tar",
            "unzip",
            "zip",
            "gzip",
            "zstd",
            "make",
            "gcc",
            "file",
            "lsof",
            "netcat",
            "openssh-client",
            "postgresql-client",
            "shellcheck",
            "sudo",
        ],
    },
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_image_has_expected_runtime() {
        assert_eq!(SANDBOX_IMAGE.name, "cimg/python:3.14-node");
        assert_eq!(SANDBOX_IMAGE.capabilities.node, Some("24"));
        assert_eq!(SANDBOX_IMAGE.capabilities.python, Some("3.14"));
    }

    #[test]
    fn capability_description_states_the_important_limits() {
        let description = SANDBOX_IMAGE.capabilities.description();
        assert!(description.contains("Ubuntu 24.04"));
        assert!(description.contains("sudo -n apt install"));
        assert!(description.contains("Python 3.14 with pip and uv"));
        assert!(description.contains("Node.js 24 with npm/pnpm/yarn"));
        assert!(description.contains("jq"));
        assert!(!description.contains("bash"));
    }
}
