#pragma once
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include <elf.h>
typedef struct Elf Elf;
typedef struct Elf_Scn Elf_Scn;
typedef enum {
    ELF_T_BYTE = 0,
    ELF_T_ADDR,
    ELF_T_DYN,
    ELF_T_EHDR,
    ELF_T_HALF,
    ELF_T_OFF,
    ELF_T_PHDR,
    ELF_T_RELA,
    ELF_T_REL,
    ELF_T_SHDR,
    ELF_T_SWORD,
    ELF_T_SYM,
    ELF_T_WORD,
    ELF_T_XWORD,
    ELF_T_SXWORD,
    ELF_T_VDEF,
    ELF_T_VDAUX,
    ELF_T_VNEED,
    ELF_T_VNAUX,
    ELF_T_NHDR,
    ELF_T_SYMINFO,
    ELF_T_MOVE,
    ELF_T_LIB,
    ELF_T_GNUHASH,
    ELF_T_AUXV,
    ELF_T_CHDR,
    ELF_T_NHDR8,
    ELF_T_RELR,
    ELF_T_NUM
} Elf_Type;
typedef struct {
    void *d_buf;
    Elf_Type d_type;
    unsigned int d_version;
    size_t d_size;
    int64_t d_off;
    size_t d_align;
} Elf_Data;
typedef enum {
    ELF_C_NULL = 0,
    ELF_C_READ,
    ELF_C_RDWR,
    ELF_C_WRITE,
    ELF_C_CLR,
    ELF_C_SET,
    ELF_C_FDDONE,
    ELF_C_FDREAD,
    ELF_C_READ_MMAP,
    ELF_C_RDWR_MMAP,
    ELF_C_WRITE_MMAP,
    ELF_C_READ_MMAP_PRIVATE,
    ELF_C_EMPTY,
    ELF_C_NUM
} Elf_Cmd;
#define ELF_F_DIRTY 0x1
#define ELF_F_LAYOUT 0x4
#define ELF_F_PERMISSIVE 0x8
typedef enum {
    ELF_K_NONE = 0,
    ELF_K_AR,
    ELF_K_COFF,
    ELF_K_ELF,
    ELF_K_NUM
} Elf_Kind;
unsigned int elf_version(unsigned int version);
Elf *elf_begin(int fildes, Elf_Cmd cmd, Elf *ref);
Elf *elf_memory(char *image, size_t size);
int elf_end(Elf *elf);
int64_t elf_update(Elf *elf, Elf_Cmd cmd);
Elf_Kind elf_kind(Elf *elf);
size_t elf_ndxscn(Elf_Scn *scn);
Elf_Scn *elf_getscn(Elf *elf, size_t index);
Elf_Scn *elf_nextscn(Elf *elf, Elf_Scn *scn);
Elf_Scn *elf_newscn(Elf *elf);
int elf_getshdrnum(Elf *elf, size_t *dst);
int elf_getshdrstrndx(Elf *elf, size_t *dst);
int elf_getshnum(Elf *elf, size_t *dst);
int elf_getshstrndx(Elf *elf, size_t *dst);
Elf32_Ehdr *elf32_getehdr(Elf *elf);
Elf64_Ehdr *elf64_getehdr(Elf *elf);
Elf32_Ehdr *elf32_newehdr(Elf *elf);
Elf64_Ehdr *elf64_newehdr(Elf *elf);
Elf_Data *elf_getdata(Elf_Scn *scn, Elf_Data *data);
Elf_Data *elf_rawdata(Elf_Scn *scn, Elf_Data *data);
Elf_Data *elf_newdata(Elf_Scn *scn);
char *elf_strptr(Elf *elf, size_t index, size_t offset);
int elf_errno(void);
const char *elf_errmsg(int error);
unsigned int elf_flagelf(Elf *elf, Elf_Cmd cmd, unsigned int flags);
unsigned int elf_flagdata(Elf_Data *data, Elf_Cmd cmd, unsigned int flags);
unsigned int elf_flagshdr(Elf_Scn *scn, Elf_Cmd cmd, unsigned int flags);
unsigned int elf_flagscn(Elf_Scn *scn, Elf_Cmd cmd, unsigned int flags);