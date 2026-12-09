use std::str::FromStr;

#[derive(clap::ValueEnum, Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum GraphicsBackend {
    #[default]
    #[value(alias = "auto")]
    Default,
    Vulkan,
    Metal,
    Dx12,
    Gl,
}

impl GraphicsBackend {
    pub fn as_str(&self) -> &'static str {
        match self {
            GraphicsBackend::Default => "default",
            GraphicsBackend::Vulkan => "vulkan",
            GraphicsBackend::Metal => "metal",
            GraphicsBackend::Dx12 => "dx12",
            GraphicsBackend::Gl => "gl",
        }
    }
}

impl FromStr for GraphicsBackend {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "default" => Ok(GraphicsBackend::Default),
            // "auto" is the launcher's spelling of the same automatic backend;
            // accept both so --graphics auto cannot fail at startup.
            "auto" => Ok(GraphicsBackend::Default),
            "vulkan" => Ok(GraphicsBackend::Vulkan),
            "metal" => Ok(GraphicsBackend::Metal),
            "dx12" => Ok(GraphicsBackend::Dx12),
            "gl" => Ok(GraphicsBackend::Gl),
            _ => Err(()),
        }
    }
}

impl From<GraphicsBackend> for wgpu::Backends {
    fn from(backend: GraphicsBackend) -> Self {
        match backend {
            GraphicsBackend::Default => wgpu::Backends::PRIMARY,
            GraphicsBackend::Vulkan => wgpu::Backends::VULKAN,
            GraphicsBackend::Metal => wgpu::Backends::METAL,
            GraphicsBackend::Dx12 => wgpu::Backends::DX12,
            GraphicsBackend::Gl => wgpu::Backends::GL,
        }
    }
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum PowerPreference {
    Low,
    #[default]
    High,
}

impl PowerPreference {
    pub fn as_str(&self) -> &'static str {
        match self {
            PowerPreference::High => "high",
            PowerPreference::Low => "low",
        }
    }
}

impl FromStr for PowerPreference {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "high" => Ok(PowerPreference::High),
            "low" => Ok(PowerPreference::Low),
            _ => Err(()),
        }
    }
}

impl From<PowerPreference> for wgpu::PowerPreference {
    fn from(preference: PowerPreference) -> Self {
        match preference {
            PowerPreference::Low => wgpu::PowerPreference::LowPower,
            PowerPreference::High => wgpu::PowerPreference::HighPerformance,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::GraphicsBackend;
    use std::str::FromStr;

    #[derive(clap::Parser)]
    struct GraphicsArgs {
        #[arg(long, value_enum)]
        graphics: GraphicsBackend,
    }

    #[test]
    fn from_str_parses_every_documented_backend() {
        assert_eq!(
            <GraphicsBackend as FromStr>::from_str("auto"),
            Ok(GraphicsBackend::Default)
        );
        assert_eq!(
            <GraphicsBackend as FromStr>::from_str("default"),
            Ok(GraphicsBackend::Default)
        );
        assert_eq!(
            <GraphicsBackend as FromStr>::from_str("vulkan"),
            Ok(GraphicsBackend::Vulkan)
        );
        assert_eq!(
            <GraphicsBackend as FromStr>::from_str("dx12"),
            Ok(GraphicsBackend::Dx12)
        );
        assert_eq!(
            <GraphicsBackend as FromStr>::from_str("gl"),
            Ok(GraphicsBackend::Gl)
        );
        assert_eq!(
            <GraphicsBackend as FromStr>::from_str("metal"),
            Ok(GraphicsBackend::Metal)
        );
        assert_eq!(<GraphicsBackend as FromStr>::from_str(""), Err(()));
        assert_eq!(<GraphicsBackend as FromStr>::from_str("auto "), Err(()));
        assert_eq!(
            <GraphicsBackend as FromStr>::from_str("vulkan; rm -rf"),
            Err(())
        );
    }

    #[test]
    fn auto_is_accepted_on_the_command_line() {
        let parsed =
            <GraphicsArgs as clap::Parser>::try_parse_from(["molehero", "--graphics", "auto"])
                .expect("auto must be a valid --graphics value");
        assert_eq!(parsed.graphics, GraphicsBackend::Default);

        let parsed =
            <GraphicsArgs as clap::Parser>::try_parse_from(["molehero", "--graphics", "default"])
                .expect("default must stay a valid --graphics value");
        assert_eq!(parsed.graphics, GraphicsBackend::Default);

        assert!(
            <GraphicsArgs as clap::Parser>::try_parse_from(["molehero", "--graphics", "nope"])
                .is_err()
        );
    }
}
