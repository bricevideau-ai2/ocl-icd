/*
 * Empty translation unit for the Rust loader build.
 *
 * The actual loader is built as a Rust static library and linked into
 * libOpenCL.la with --whole-archive.  libtool needs at least one C source
 * to drive the link, so this file exists.
 */
void ocl_icd_rust_loader_shim(void) {}
