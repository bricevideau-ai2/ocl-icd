use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest_dir.parent().unwrap().to_path_buf();
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    let database = env::var("OCL_ICD_DATABASE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("ocl_interface.yaml"));
    let headers = env::var("OCL_ICD_HEADERS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("khronos-headers").join("CL"));
    let ruby = env::var("RUBY").unwrap_or_else(|_| "ruby".to_string());
    let generator = root.join("rust").join("gen_rust.rb");

    let status = Command::new(&ruby)
        .arg(&generator)
        .arg("--database")
        .arg(&database)
        .arg("--headers")
        .arg(&headers)
        .arg("--output")
        .arg(out_dir.join("generated.rs"))
        .arg("--config")
        .arg(out_dir.join("config.rs"))
        .arg("--exports")
        .arg(out_dir.join("exports.txt"))
        .status()
        .expect("failed to run ruby generator");
    if !status.success() {
        panic!("rust/gen_rust.rb failed");
    }

    println!("cargo:rerun-if-changed={}", generator.display());
    println!("cargo:rerun-if-changed={}", database.display());
    println!("cargo:rerun-if-changed={}", root.join("icd_generator.rb").display());
    println!("cargo:rerun-if-env-changed=OCL_ICD_DATABASE");
    println!("cargo:rerun-if-env-changed=OCL_ICD_HEADERS");
    println!("cargo:rerun-if-env-changed=OCL_ICD_VENDORDIR");
    println!("cargo:rerun-if-env-changed=OCL_ICD_LAYERDIR");
    println!("cargo:rerun-if-env-changed=OCL_ICD_VERSION");
    println!("cargo:rerun-if-env-changed=OCL_ICD_NAME");
    println!("cargo:rerun-if-env-changed=OCL_ICD_OPENCL_VERSION");
    println!("cargo:rerun-if-env-changed=OCL_ICD_DEBUG");
    let _ = Path::new("");
}
