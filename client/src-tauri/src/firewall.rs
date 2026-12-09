use std::path::Path;

#[cfg(windows)]
mod windows {
    use super::*;
    use std::process::Command;

    pub const UDP_RULE: &str = "PS5 Payload Hub - DNS UDP";
    pub const TCP_RULE: &str = "PS5 Payload Hub - DNS TCP";

    /// Check both DNS rules without requiring elevation.
    pub fn dns_rules_present() -> bool {
        rule_present(UDP_RULE) && rule_present(TCP_RULE)
    }

    fn rule_present(name: &str) -> bool {
        // Pass the whole `name=...` token as one argument so spaces in the
        // rule name survive Windows command-line quoting.
        let token = format!("name={name}");
        match Command::new("netsh")
            .args(["advfirewall", "firewall", "show", "rule", &token])
            .output()
        {
            Ok(output) => {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout)
                        .to_ascii_lowercase()
                        .contains(&name.to_ascii_lowercase())
            }
            Err(_) => false,
        }
    }

    /// Ask for elevation (the UAC prompt is the user confirmation) and add the
    /// inbound DNS rules for the Private/Domain profiles.
    pub fn ensure_dns_rules(app_data_dir: &Path) -> Result<(), String> {
        if dns_rules_present() {
            return Ok(());
        }

        std::fs::create_dir_all(app_data_dir)
            .map_err(|err| format!("could not create {}: {err}", app_data_dir.display()))?;

        let script_path = app_data_dir.join("firewall-dns.ps1");
        let script = r#"$ErrorActionPreference = 'SilentlyContinue'
$rules = @(
  @{ Name = 'PS5 Payload Hub - DNS UDP'; Protocol = 'UDP' },
  @{ Name = 'PS5 Payload Hub - DNS TCP'; Protocol = 'TCP' }
)
foreach ($rule in $rules) {
  $existing = Get-NetFirewallRule -DisplayName $rule.Name -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($existing) {
    if ($existing.Enabled -ne 'True') {
      Enable-NetFirewallRule -DisplayName $rule.Name -ErrorAction SilentlyContinue
    }
  } else {
    New-NetFirewallRule -DisplayName $rule.Name -Direction Inbound -Action Allow -Protocol $rule.Protocol -LocalPort 53 -Profile Private,Domain -Enabled True -ErrorAction SilentlyContinue | Out-Null
  }
}
"#;

        std::fs::write(&script_path, script)
            .map_err(|err| format!("could not write {}: {err}", script_path.display()))?;

        let escaped = script_path.display().to_string().replace('\'', "''");
        let command = format!(
            "Start-Process -FilePath powershell.exe -Verb RunAs -Wait -WindowStyle Hidden \
             -ArgumentList '-NoProfile','-WindowStyle','Hidden','-ExecutionPolicy','Bypass','-File','{escaped}'"
        );

        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &command,
            ])
            .status()
            .map_err(|err| format!("could not start the elevation prompt: {err}"))?;

        if !status.success() {
            return Err("the elevation prompt was cancelled or the helper failed".to_string());
        }

        if dns_rules_present() {
            Ok(())
        } else {
            Err("the firewall rules are still missing after elevation".to_string())
        }
    }
}

#[cfg(windows)]
pub use windows::{dns_rules_present, ensure_dns_rules};

#[cfg(not(windows))]
pub fn dns_rules_present() -> bool {
    true
}

#[cfg(not(windows))]
pub fn ensure_dns_rules(_app_data_dir: &Path) -> Result<(), String> {
    Ok(())
}
