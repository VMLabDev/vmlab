/*
 * kvm-guest: a small guest through /dev/kvm, for the seam of card Z20 of
 * phase asahi (E9 of hv/docs/plans/phase-asahi/DESIGN.md). It runs in the
 * initramfs of the Linux at EL2 on the machine `apple-m1`, whose KVM then
 * runs this guest at EL1 under stage 2 of the emulated CPU.
 *
 * The guest is eleven instructions in one page of memory: it reads a word
 * from a second page, adds one, writes it back, writes it to an address
 * that no memory slot holds (an MMIO exit), reads that address (another),
 * stores what it read, reads its virtual counter, and asks PSCI to turn
 * the machine off by HVC. The second page logs its dirty pages, so KVM
 * write-protects it in stage 2 and the first write takes a permission
 * fault of stage 2. Each page is mapped by KVM at its first access: the
 * first fetch and the first read take translation faults of stage 2.
 *
 * It prints what it saw, line by line, and "kvm-guest: ok" when every
 * value is the one expected, else "kvm-guest: FAILED" and why.
 *
 * Built static with the Arm GNU toolchain that scripts/guest-toolchains.sh
 * pins (hv/scripts/asahi-kvm-guest.sh). Written from the KVM API document
 * of the Linux tree (Documentation/virt/kvm/api.rst) and <linux/kvm.h>.
 */
#include <errno.h>
#include <fcntl.h>
#include <linux/kvm.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>

#define CODE_IPA 0x40000000ULL
#define MMIO_IPA 0x10000000ULL
#define MMIO_READ 0x123456789abcdef0ULL
#define FIRST 0x2aULL
#define PSCI_SYSTEM_OFF 0x84000008U

#define CORE_REG(name) \
	(KVM_REG_ARM64 | KVM_REG_SIZE_U64 | KVM_REG_ARM_CORE | \
	 (offsetof(struct kvm_regs, name) / sizeof(uint32_t)))

static int failed;

static void check(int good, const char *what)
{
	if (!good) {
		printf("kvm-guest: FAILED: %s\n", what);
		failed = 1;
	}
}

/* MOVZ and MOVK of a 64-bit register: `hw` is the shift / 16. */
static uint32_t movz(int rd, uint32_t imm, int hw)
{
	return 0xd2800000u | (uint32_t)hw << 21 | (imm & 0xffff) << 5 | (uint32_t)rd;
}

static uint32_t movk(int rd, uint32_t imm, int hw)
{
	return 0xf2800000u | (uint32_t)hw << 21 | (imm & 0xffff) << 5 | (uint32_t)rd;
}

int main(void)
{
	long page = sysconf(_SC_PAGESIZE);
	uint64_t data_ipa = CODE_IPA + (uint64_t)page;
	int kvm = open("/dev/kvm", O_RDWR | O_CLOEXEC);
	if (kvm < 0) {
		printf("kvm-guest: FAILED: open /dev/kvm: %s\n", strerror(errno));
		return 1;
	}
	int api = ioctl(kvm, KVM_GET_API_VERSION, 0);
	int ipa_bits = ioctl(kvm, KVM_CHECK_EXTENSION, KVM_CAP_ARM_VM_IPA_SIZE);
	printf("kvm-guest: api %d, ipa %d bits, page %ld\n", api, ipa_bits, page);
	check(api == KVM_API_VERSION, "the API version");
	int vm = ioctl(kvm, KVM_CREATE_VM, 0);
	if (vm < 0) {
		printf("kvm-guest: FAILED: KVM_CREATE_VM: %s\n", strerror(errno));
		return 1;
	}
	uint8_t *code = mmap(NULL, page, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
	uint8_t *data = mmap(NULL, page, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
	if (code == MAP_FAILED || data == MAP_FAILED) {
		printf("kvm-guest: FAILED: mmap\n");
		return 1;
	}
	uint32_t words[] = {
		movz(1, (uint32_t)data_ipa, 0),
		movk(1, (uint32_t)(data_ipa >> 16), 1),
		0xf9400022u,                  /* ldr x2, [x1] */
		0x91000442u,                  /* add x2, x2, #1 */
		0xf9000022u,                  /* str x2, [x1] */
		movz(3, (uint32_t)(MMIO_IPA >> 16), 1),
		0xf9000062u,                  /* str x2, [x3] */
		0xf9400064u,                  /* ldr x4, [x3] */
		0xf9000424u,                  /* str x4, [x1, #8] */
		0xd53be045u,                  /* mrs x5, cntvct_el0 */
		0xf9000825u,                  /* str x5, [x1, #16] */
		movz(0, PSCI_SYSTEM_OFF & 0xffff, 0),
		movk(0, PSCI_SYSTEM_OFF >> 16, 1),
		0xd4000002u,                  /* hvc #0 */
	};
	memcpy(code, words, sizeof(words));
	memset(data, 0, page);
	memcpy(data, &(uint64_t){FIRST}, 8);
	struct kvm_userspace_memory_region slot = {
		.slot = 0,
		.guest_phys_addr = CODE_IPA,
		.memory_size = (uint64_t)page,
		.userspace_addr = (uintptr_t)code,
	};
	check(ioctl(vm, KVM_SET_USER_MEMORY_REGION, &slot) == 0, "the slot of the code");
	slot = (struct kvm_userspace_memory_region){
		.slot = 1,
		.flags = KVM_MEM_LOG_DIRTY_PAGES,
		.guest_phys_addr = data_ipa,
		.memory_size = (uint64_t)page,
		.userspace_addr = (uintptr_t)data,
	};
	check(ioctl(vm, KVM_SET_USER_MEMORY_REGION, &slot) == 0, "the slot of the data");
	int vcpu = ioctl(vm, KVM_CREATE_VCPU, 0);
	if (vcpu < 0) {
		printf("kvm-guest: FAILED: KVM_CREATE_VCPU: %s\n", strerror(errno));
		return 1;
	}
	struct kvm_vcpu_init init;
	memset(&init, 0, sizeof(init));
	check(ioctl(vm, KVM_ARM_PREFERRED_TARGET, &init) == 0, "the preferred target");
	init.features[0] |= 1u << KVM_ARM_VCPU_PSCI_0_2;
	if (ioctl(vcpu, KVM_ARM_VCPU_INIT, &init) != 0) {
		printf("kvm-guest: FAILED: KVM_ARM_VCPU_INIT: %s\n", strerror(errno));
		return 1;
	}
	uint64_t pc = CODE_IPA;
	struct kvm_one_reg reg = {.id = CORE_REG(regs.pc), .addr = (uintptr_t)&pc};
	check(ioctl(vcpu, KVM_SET_ONE_REG, &reg) == 0, "the PC");
	int size = ioctl(kvm, KVM_GET_VCPU_MMAP_SIZE, 0);
	struct kvm_run *run = mmap(NULL, (size_t)size, PROT_READ | PROT_WRITE, MAP_SHARED, vcpu, 0);
	if (run == MAP_FAILED) {
		printf("kvm-guest: FAILED: mmap of kvm_run\n");
		return 1;
	}
	int writes = 0, reads = 0, off = 0;
	for (int exits = 0; exits < 16 && !off; exits++) {
		if (ioctl(vcpu, KVM_RUN, 0) != 0) {
			printf("kvm-guest: FAILED: KVM_RUN: %s\n", strerror(errno));
			return 1;
		}
		switch (run->exit_reason) {
		case KVM_EXIT_MMIO: {
			uint64_t value = 0;
			if (run->mmio.is_write) {
				memcpy(&value, run->mmio.data, run->mmio.len);
				printf("kvm-guest: mmio write %#llx, %u bytes, %#llx\n",
				       (unsigned long long)run->mmio.phys_addr, run->mmio.len,
				       (unsigned long long)value);
				check(run->mmio.phys_addr == MMIO_IPA && run->mmio.len == 8 &&
				      value == FIRST + 1, "the MMIO write");
				writes++;
			} else {
				printf("kvm-guest: mmio read %#llx, %u bytes\n",
				       (unsigned long long)run->mmio.phys_addr, run->mmio.len);
				check(run->mmio.phys_addr == MMIO_IPA && run->mmio.len == 8, "the MMIO read");
				value = MMIO_READ;
				memcpy(run->mmio.data, &value, 8);
				reads++;
			}
			break;
		}
		case KVM_EXIT_SYSTEM_EVENT:
			printf("kvm-guest: system event %u\n", run->system_event.type);
			check(run->system_event.type == KVM_SYSTEM_EVENT_SHUTDOWN, "the PSCI call");
			off = 1;
			break;
		default:
			printf("kvm-guest: FAILED: exit reason %u\n", run->exit_reason);
			return 1;
		}
	}
	uint64_t values[3];
	memcpy(values, data, sizeof(values));
	printf("kvm-guest: ram %#llx %#llx, counter %#llx\n", (unsigned long long)values[0],
	       (unsigned long long)values[1], (unsigned long long)values[2]);
	check(off, "the guest turned the machine off");
	check(writes == 1 && reads == 1, "one MMIO write and one MMIO read");
	check(values[0] == FIRST + 1, "the write to RAM");
	check(values[1] == MMIO_READ, "the value of the MMIO read in RAM");
	uint64_t bitmap[4] = {0};
	struct kvm_dirty_log log = {.slot = 1, .dirty_bitmap = bitmap};
	check(ioctl(vm, KVM_GET_DIRTY_LOG, &log) == 0, "the dirty log");
	printf("kvm-guest: dirty %#llx\n", (unsigned long long)bitmap[0]);
	check(bitmap[0] == 1, "the page of the data is dirty");
	printf(failed ? "kvm-guest: FAILED\n" : "kvm-guest: ok\n");
	return failed;
}
