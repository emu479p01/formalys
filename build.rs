fn main() {
    println!("cargo:rerun-if-env-changed=FORMALYS_BUILD_VERSION");
    println!("cargo:rerun-if-env-changed=FORMALYS_BUILD_SCHEMA");
}
